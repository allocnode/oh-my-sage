//! The hub's existing EC-JPAKE layout. Consuming each round makes a failed
//! exchange terminal; a new attempt needs a separate explicit login.
use k256::{
    FieldBytes, ProjectivePoint as Point, PublicKey, Scalar, U256,
    elliptic_curve::{PrimeField, ops::Reduce, sec1::ToEncodedPoint},
};
use mijia_service::{Error, Result, ports::LoginCode};
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{Exchange, ROUND_ONE, ROUND_TWO, frame, payload};

const GROUP: &[u8] = &[3, 0, 22];
const PROOF_BYTES: usize = 165;

fn random() -> Result<Zeroizing<Scalar>> {
    let mut bytes = Zeroizing::new([0; 32]);
    loop {
        OsRng
            .try_fill_bytes(bytes.as_mut())
            .map_err(|_| Error::Unavailable("randomness"))?;
        if let Some(s) = Option::<Scalar>::from(Scalar::from_repr((*bytes).into()))
            && s != Scalar::ZERO
        {
            return Ok(Zeroizing::new(s));
        }
    }
}

fn point_bytes(point: Point) -> Result<[u8; 65]> {
    point
        .to_affine()
        .to_encoded_point(false)
        .as_bytes()
        .try_into()
        .map_err(|_| Error::Protocol("identity element"))
}

fn point(bytes: &[u8]) -> Result<Point> {
    if bytes.len() != 66 || bytes[..2] != [65, 4] {
        return Err(Error::Protocol("point encoding"));
    }
    PublicKey::from_sec1_bytes(&bytes[1..])
        .map(Point::from)
        .map_err(|_| Error::Protocol("invalid point"))
}

fn challenge(generator: Point, commitment: Point, public: Point, role: &[u8]) -> Result<Scalar> {
    let mut hash = Sha256::new();
    for p in [generator, commitment, public] {
        hash.update(65_u32.to_be_bytes());
        hash.update(point_bytes(p)?);
    }
    hash.update((role.len() as u32).to_be_bytes());
    hash.update(role);
    Ok(<Scalar as Reduce<U256>>::reduce_bytes(&hash.finalize()))
}

fn prove(base: Point, x: &Scalar, witness: &Scalar, role: &[u8]) -> Result<Vec<u8>> {
    let public = base * x;
    let commitment = base * witness;
    let response = *witness - challenge(base, commitment, public, role)? * x;
    let mut bytes = Vec::with_capacity(PROOF_BYTES);
    for p in [public, commitment] {
        bytes.push(65);
        bytes.extend_from_slice(&point_bytes(p)?);
    }
    bytes.push(32);
    bytes.extend_from_slice(&response.to_bytes());
    Ok(bytes)
}

fn verify(base: Point, bytes: &[u8]) -> Result<Point> {
    if bytes.len() != PROOF_BYTES || bytes[132] != 32 {
        return Err(Error::Protocol("proof length"));
    }
    let public = point(&bytes[..66])?;
    let commitment = point(&bytes[66..132])?;
    let mut response = FieldBytes::default();
    response.copy_from_slice(&bytes[133..]);
    let response = Option::<Scalar>::from(Scalar::from_repr(response))
        .ok_or(Error::Protocol("invalid scalar"))?;
    let h = challenge(base, commitment, public, b"server")?;
    if public * h + base * response != commitment {
        return Err(Error::Protocol("peer proof"));
    }
    Ok(public)
}

pub struct FirstRound {
    first: Point,
    second: Zeroizing<Scalar>,
    factor: Zeroizing<Scalar>,
}

impl FirstRound {
    fn input(code: LoginCode) -> Zeroizing<Scalar> {
        let mut secret = Zeroizing::new([0; 32]);
        secret[26..].copy_from_slice(code.into_bytes().as_ref());
        Zeroizing::new(<Scalar as Reduce<U256>>::reduce_bytes(&(*secret).into()))
    }

    pub fn begin(code: LoginCode) -> Result<(Self, Vec<u8>)> {
        Self::start(
            &Self::input(code),
            random()?,
            random()?,
            random()?,
            random()?,
        )
    }

    fn start(
        secret: &Scalar,
        a: Zeroizing<Scalar>,
        b: Zeroizing<Scalar>,
        vk: Zeroizing<Scalar>,
        wk: Zeroizing<Scalar>,
    ) -> Result<(Self, Vec<u8>)> {
        let mut bytes = prove(Point::GENERATOR, &a, &vk, b"client")?;
        bytes.extend(prove(Point::GENERATOR, &b, &wk, b"client")?);
        let first = Point::GENERATOR * *a;
        let factor = Zeroizing::new(*b * secret);
        Ok((
            Self {
                first,
                second: b,
                factor,
            },
            frame(ROUND_ONE, &bytes),
        ))
    }

    pub fn accept(self, message: &[u8]) -> Result<(SecondRound, Vec<u8>)> {
        self.next(message, random()?)
    }

    fn next(self, message: &[u8], witness: Zeroizing<Scalar>) -> Result<(SecondRound, Vec<u8>)> {
        let bytes = payload(message, ROUND_ONE)?;
        if bytes.len() != 2 * PROOF_BYTES {
            return Err(Error::Protocol("first round length"));
        }
        let third = verify(Point::GENERATOR, &bytes[..PROOF_BYTES])?;
        let fourth = verify(Point::GENERATOR, &bytes[PROOF_BYTES..])?;
        let client_base = self.first + third + fourth;
        let peer_base = self.first + Point::GENERATOR * *self.second + third;
        let proof = prove(client_base, &self.factor, &witness, b"client")?;
        Ok((
            SecondRound {
                peer_base,
                fourth,
                second: self.second,
                factor: self.factor,
            },
            frame(ROUND_TWO, &proof),
        ))
    }
}

pub struct SecondRound {
    peer_base: Point,
    fourth: Point,
    second: Zeroizing<Scalar>,
    factor: Zeroizing<Scalar>,
}

impl SecondRound {
    fn derive(self, message: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
        let proof = payload(message, ROUND_TWO)?
            .strip_prefix(GROUP)
            .ok_or(Error::Protocol("peer group"))?;
        let value = verify(self.peer_base, proof)?;
        let point = Zeroizing::new((value - self.fourth * *self.factor) * *self.second);
        let bytes = Zeroizing::new(point_bytes(*point)?);
        Ok(Zeroizing::new(Sha256::digest(&bytes[1..33]).into()))
    }

    pub fn accept(self, message: &[u8]) -> Result<Exchange> {
        let material = self.derive(message)?;
        Exchange::new(&material[..24])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(n: u32) -> Zeroizing<Scalar> {
        Zeroizing::new(Scalar::from(n))
    }

    // 只在测试构建中复现 TypeScript 夹具中的公开输入。
    impl FirstRound {
        pub(crate) fn fixture_begin() -> Result<(Self, Vec<u8>)> {
            let input = Self::input(LoginCode::parse("0".repeat(6))?);
            Self::start(&input, fixed(2), fixed(3), fixed(11), fixed(13))
        }

        pub(crate) fn fixture_accept(self, message: &[u8]) -> Result<(SecondRound, Vec<u8>)> {
            self.next(message, fixed(29))
        }
    }
    fn digest(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    // Public toy scalars. the archived reference client independently
    // reproduces all five known answers using the TypeScript reference.
    #[test]
    fn public_conformance_digests() {
        let expected = &super::super::wire_fixture()["toyDigests"];
        let (first, message) =
            FirstRound::start(&fixed(23), fixed(2), fixed(3), fixed(11), fixed(13)).unwrap();
        assert_eq!(digest(&message[1..]), expected[0]);
        let mut peer = prove(Point::GENERATOR, &fixed(5), &fixed(17), b"server").unwrap();
        peer.extend(prove(Point::GENERATOR, &fixed(7), &fixed(19), b"server").unwrap());
        assert_eq!(digest(&peer), expected[1]);
        let (second, message) = first.next(&frame(ROUND_ONE, &peer), fixed(29)).unwrap();
        assert_eq!(digest(&message[1..]), expected[2]);
        let peer = prove(
            Point::GENERATOR * Scalar::from(10u32),
            &fixed(7 * 23),
            &fixed(31),
            b"server",
        )
        .unwrap();
        assert_eq!(digest(&peer), expected[3]);
        let key = second
            .derive(&frame(ROUND_TWO, &[GROUP, &peer].concat()))
            .unwrap();
        assert_eq!(digest(key.as_ref()), expected[4]);
    }

    #[test]
    fn reject_unexpected_input_and_wrong_role() {
        let mut bytes = prove(Point::GENERATOR, &fixed(2), &fixed(3), b"client").unwrap();
        assert!(verify(Point::GENERATOR, &bytes).is_err());
        bytes[132] = 31;
        assert!(verify(Point::GENERATOR, &bytes).is_err());
        assert!(verify(Point::GENERATOR, &bytes[..5]).is_err());
        assert!(super::super::accept_protocol(b"\x02{\"protocol\":\"passcode\"}").is_ok());
        assert!(matches!(
            payload(&[4], ROUND_TWO),
            Err(Error::LoginRejected)
        ));
    }
}
