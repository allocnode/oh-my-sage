'use client';

import React, {useState, useMemo} from 'react';
import {
    Typography,
    Space,
    Tag,
    Collapse,
    Badge,
    Empty,
    Spin,
    Input,
    Button,
} from 'antd';
import {
    HomeOutlined,
    SearchOutlined,
    LoadingOutlined,
    BulbOutlined,
    ThunderboltOutlined,
    LockOutlined,
    CameraOutlined,
    SyncOutlined,
} from '@ant-design/icons';
import {useUi} from '@/i18n/ui';

const {Text} = Typography;

interface Device {
    did: string;
    name?: string;
    model?: string;
    modelName?: string;
    online: boolean;
    roomName?: string;
}

interface DevicePanelProps {
    devices?: Device[];
    stats?: {
        total: number;
        online: number;
        offline: number;
        rooms: number;
    };
    loading?: boolean;
    onRefresh?: () => void;
}

interface Room {
    name: string;
    deviceCount: number;
    devices: Device[];
}

/**
 * 获取设备图标
 */
function getDeviceIcon(model = '') {
    if (model.includes('light') || model.includes('lamp')) return <BulbOutlined/>;
    if (model.includes('switch') || model.includes('plug')) return <ThunderboltOutlined/>;
    if (model.includes('camera')) return <CameraOutlined/>;
    if (model.includes('lock') || model.includes('door')) return <LockOutlined/>;
    return <BulbOutlined/>;
}

export default function DevicePanel({
                                        devices: propDevices,
                                        stats: propStats,
                                        loading: propLoading,
                                        onRefresh,
                                    }: DevicePanelProps) {
    const t = useUi();
    const [searchText, setSearchText] = useState('');

    // 按房间分组（设备列表变化时重新计算）
    const rooms = useMemo<Room[]>(() => {
        const roomMap: Record<string, Device[]> = Object.create(null);
        (propDevices || []).forEach(device => {
            const roomName = device.roomName || t.ungrouped;
            if (!roomMap[roomName]) {
                roomMap[roomName] = [];
            }
            roomMap[roomName].push(device);
        });
        return Object.entries(roomMap).map(([name, devs]) => ({
            name,
            deviceCount: devs.length,
            devices: devs,
        }));
    }, [propDevices, t]);

    // 过滤设备
    const filteredRooms = rooms.map(room => ({
        ...room,
        devices: room.devices.filter(d =>
            (d.name || d.did).toLowerCase().includes(searchText.toLowerCase()) ||
            (d.model || '').toLowerCase().includes(searchText.toLowerCase())
        ),
    })).filter(room => room.devices.length > 0);

    return (
        <div style={{height: '100%', minHeight: 0, display: 'flex', flexDirection: 'column'}}>
            {/* 头部 */}
            <div style={{padding: '16px', borderBottom: '1px solid var(--border-subtle)'}}>
                <div style={{display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 12}}>
                    <Text strong>{t.devices}</Text>
                    <Button
                        icon={<SyncOutlined/>}
                        size="small"
                        onClick={onRefresh}
                        loading={propLoading}
                    >
                        {t.refresh}
                    </Button>
                </div>

                {propStats && (
                    <div style={{marginBottom: 12}}>
                        <Tag color="success">{t.online}: {propStats.online}</Tag>
                        <Tag color="error">{t.offline}: {propStats.offline}</Tag>
                        <Tag>{t.rooms}: {propStats.rooms}</Tag>
                    </div>
                )}

                <Input
                    aria-label={t.searchDevices}
                    placeholder={t.searchDevices}
                    prefix={<SearchOutlined/>}
                    value={searchText}
                    onChange={(e) => setSearchText(e.target.value)}
                    allowClear
                />
            </div>

            {/* 设备列表 */}
            <div style={{flex: 1, minHeight: 0, overflow: 'auto', padding: '0 16px'}}>
                {propLoading ? (
                    <div style={{textAlign: 'center', padding: 40}}>
                        <Spin indicator={<LoadingOutlined style={{fontSize: 24}} spin/>}/>
                        <Text type="secondary" style={{display: 'block', marginTop: 16}}>{t.loading}</Text>
                    </div>
                ) : filteredRooms.length === 0 ? (
                    <Empty description={t.noDevices} style={{marginTop: 40}}/>
                ) : (
                    <Collapse
                        defaultActiveKey={filteredRooms.map((_, i) => i.toString())}
                        items={filteredRooms.map((room, index) => ({
                            key: index.toString(),
                            label: (
                                <Space>
                                    <HomeOutlined/>
                                    <Text>{room.name}</Text>
                                    <Badge count={room.deviceCount} size="small"/>
                                </Space>
                            ),
                            children: (
                                <div>
                                    {room.devices.map(device => (
                                        <div
                                            key={device.did}
                                            style={{
                                                display: 'flex',
                                                justifyContent: 'space-between',
                                                alignItems: 'center',
                                                padding: '8px 0',
                                                borderBottom: '1px solid var(--border-subtle)',
                                            }}
                                        >
                                            <Space>
                                                {getDeviceIcon(device.model)}
                                                <Text>{device.name || device.did}</Text>
                                            </Space>
                                            <Tag color={device.online ? 'success' : 'default'}>
                                                {device.online ? t.online : t.offline}
                                            </Tag>
                                        </div>
                                    ))}
                                </div>
                            ),
                        }))}
                    />
                )}
            </div>
        </div>
    );
}
