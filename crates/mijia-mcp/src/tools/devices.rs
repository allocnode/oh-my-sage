use super::*;
use mijia_service::preferences;
impl Operations {
    pub fn with_reader(mut self, reader: Option<Arc<dyn Reader>>) -> Self {
        self.reader = reader;
        self
    }
    pub fn with_camera(mut self, camera: Option<Camera>) -> Self {
        self.camera = camera;
        self
    }
    pub async fn watch_properties(self: Arc<Self>) {
        if let Some(reader) = &self.reader {
            reader.start_native();
            if reader.native_hub() {
                tokio::spawn(self.clone().watch_roster());
            }
        }
        let mut cursor = String::new();
        let mut generation = None;
        let mut delay = 1;
        loop {
            tokio::time::sleep(Duration::from_secs(delay)).await;
            let Ok(session) = self.device_session() else {
                delay = 5;
                continue;
            };
            if generation != Some(session.inventory.generation()) {
                cursor.clear();
                generation = Some(session.inventory.generation());
            }
            match session.telemetry.events(&session.inventory, &cursor).await {
                Ok(next) => {
                    cursor = next;
                    delay = 2;
                }
                Err(_) => {
                    delay = (delay * 2).min(60);
                }
            }
        }
    }

    pub(super) async fn device_control(&self, name: &str, args: &Value) -> Result<Value> {
        use mijia_service::control;
        let reader = self.reader.as_deref();
        if name == "mijia_climate" {
            let r = reader
                .filter(|r| r.native_vrf().is_some())
                .ok_or(Error::Unavailable("no native VRF binding"))?;
            if args["execute"] == true {
                let _guard = self.native.climate.write().await;
                self.native_allowed(r)?;
                self.manual_climate(args);
                let v = control::climate::native(r, args).await?;
                self.record_climate(r, &v).await;
                return Ok(v);
            }
            let _guard = self.native.climate.read().await;
            self.native_allowed(r)?;
            let mut v = control::climate::native(r, args).await?;
            self.record_climate(r, &v).await;
            v["automation"] = self.automation_status().await?;
            return Ok(v);
        }
        let session = self.device_session()?;
        if name == "mijia_control_capabilities" {
            return control::capabilities(
                &session.inventory,
                &session.preferences().await?,
                reader,
                args,
            )
            .await;
        }
        let _serial = self.native.actions.lock().await;
        let _guard = if self.offline_session(&session) {
            None
        } else {
            Some(self.connections.writer().lock().await)
        };
        if !Arc::ptr_eq(&session, &self.device_session()?) {
            return Err(Error::Conflict("gateway session changed"));
        }
        let result = control::control(
            &session.inventory,
            &session.preferences().await?,
            reader,
            args,
        )
        .await?;
        if args["execute"] == true {
            let mut sent = std::collections::HashSet::new();
            for item in result["items"].as_array().into_iter().flatten() {
                if matches!(
                    item["status"].as_str(),
                    Some("verified" | "accepted" | "uncertain" | "mismatch")
                ) && let Some(did) = item["did"].as_str()
                    && sent.insert(did)
                {
                    session.telemetry.invalidate_device(did);
                }
            }
        }
        Ok(result)
    }

    pub(super) async fn camera_control(&self, args: &Value) -> Result<Value> {
        let camera = self
            .camera
            .as_ref()
            .ok_or(Error::Unavailable("摄像机直连未启用"))?;
        self.connected()?
            .writer
            .camera_control(camera, string(args, "did")?, args)
            .await
    }

    pub(super) async fn calibrate_camera(&self, args: &Value) -> Result<Value> {
        let camera = self
            .camera
            .as_ref()
            .ok_or(Error::Unavailable("摄像机校准未启用"))?;
        self.connected()?
            .writer
            .calibrate_camera(camera, string(args, "did")?, args["execute"] == true)
            .await
    }

    pub(super) async fn preferences(&self, args: &Value) -> Result<Value> {
        // 仅更新本地偏好。切换网关和绑定目标不能交错。
        let _guard = self.connections.writer().lock().await;
        let active = self.connected()?;
        preferences::manage(self.state.as_ref(), &active.inventory, args).await
    }
}
impl Connected {
    pub(super) async fn preferences(&self) -> Result<Value> {
        preferences::load(self.state.as_ref(), self.inventory.lease().hub.identity()).await
    }
}
