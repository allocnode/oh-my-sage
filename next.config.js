/** @type {import('next').NextConfig} */
const nextConfig = {
  experimental: {
    // 服务器端外部包（Next 14 的写法；Next 15 起改为顶层 serverExternalPackages）
    serverComponentsExternalPackages: ['ws', 'elliptic', 'bn.js'],
  },
  
  // Webpack 配置
  webpack: (config, { isServer }) => {
    // NodeNext uses .js specifiers for TypeScript modules shared with the MCP build.
    config.resolve.extensionAlias = {...config.resolve.extensionAlias, '.js': ['.js', '.ts', '.tsx']};
    if (!isServer) {
      // 客户端不包含这些模块
      config.resolve.fallback = {
        ...config.resolve.fallback,
        fs: false,
        net: false,
        tls: false,
        ws: false,
      };
    }
    return config;
  },
  
};

module.exports = nextConfig;
