import {webJson, webText} from '@/server/locale';
import {NextRequest} from 'next/server';
import {getGateway} from '@/server/gateway/shared';
import {NativeGateway} from '@/server/gateway/native';
import {getDeviceList} from '@/core/tools/gatewayCache';
import {GATEWAY_NOT_CONNECTED} from '@/server/apiErrors';

export const runtime = 'nodejs';
export const dynamic = 'force-dynamic';

/** 设备表中网页用到、但核心类型未声明的字段 */
interface DeviceListEntry {
    name: string;
    model: string;
    modelName: string;
    online: boolean;
    roomId?: string;
    roomName?: string;
    icon?: string;
}

export async function GET(request: NextRequest) {
    try {
        const {searchParams} = new URL(request.url);
        const roomFilter = searchParams.get('room');
        const onlineOnly = searchParams.get('online') === 'true';
        // 手动刷新时跳过 30 秒缓存
        const force = searchParams.get('refresh') === 'true';

        const gateway = await getGateway();
        if (!gateway) {
            return webJson({
                success: false,
                error: '未连接到网关',
                code: GATEWAY_NOT_CONNECTED,
                message: '请先登录连接网关',
                devices: [],
                rooms: [],
            }, {status: 400});
        }

        // 与 Agent 工具共用设备表缓存，避免面板和对话各拉一遍
        const devList = gateway instanceof NativeGateway
            ? await gateway.devices()
            : await getDeviceList(gateway, {force}) as unknown as Record<string, DeviceListEntry>;

        let deviceList = Object.entries(devList).map(([did, device]) => ({
            did,
            name: device.name,
            model: device.model,
            modelName: device.modelName,
            online: device.online,
            roomId: device.roomId,
            roomName: device.roomName || webText('未分组'),
            icon: device.icon,
        }));

        if (onlineOnly) {
            deviceList = deviceList.filter(d => d.online);
        }
        if (roomFilter) {
            deviceList = deviceList.filter(d => d.roomName === roomFilter || d.roomId === roomFilter);
        }

        const rooms: Record<string, typeof deviceList> = Object.create(null);
        deviceList.forEach(d => {
            const roomName = d.roomName || webText('未分组');
            if (!rooms[roomName]) rooms[roomName] = [];
            rooms[roomName].push(d);
        });

        const stats = {
            total: deviceList.length,
            online: deviceList.filter(d => d.online).length,
            offline: deviceList.filter(d => !d.online).length,
            rooms: Object.keys(rooms).length,
        };

        return webJson({
            success: true,
            timestamp: new Date().toISOString(),
            stats,
            devices: deviceList,
            rooms: Object.entries(rooms).map(([name, devices]) => ({
                name,
                deviceCount: devices.length,
                devices,
            })),
        });
    } catch (error) {
        console.error('设备 API 错误:', error);
        return webJson({
            success: false,
            error: '获取设备列表失败',
            message: error instanceof Error ? error.message : '未知错误',
            devices: [],
            rooms: [],
        }, {status: 500});
    }
}
