// 测试夹具：导入编程入口后打印导出名；若导入会启动 stdio 服务，进程会一直等待输入而不退出
import * as entry from '../../../src/mcp/index';

console.log(Object.keys(entry).sort().join(','));
