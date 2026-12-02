export function applicationDisplayName(app: { appId: string; publisherId: string; name: string }) {
  if (app.appId === 'com.attson.image' && app.publisherId === 'com.attson' && app.name === 'AT.Image') {
    return '图片工具';
  }
  return app.name;
}
