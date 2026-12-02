import { describe, expect, it } from 'vitest';

import { permissionDescription } from './permissionDescription';

describe('plugin permission descriptions', () => {
  it.each([
    ['host.app.activate', '打开其他已安装应用'],
    ['host.clipboard.write', '写入系统剪贴板'],
    ['host.external.open', '使用系统默认应用打开外部链接'],
    ['host.video.extract', '解析视频链接'],
    ['host.ui.shortcuts', '注册和管理该应用的全局快捷键。'],
    ['host.image.process', '处理你选择的图片，包括压缩、格式转换、EXIF 和 OCR。'],
    ['host.image.capture', '进行屏幕截图和录屏，并管理捕获资源。'],
    ['host.network.diagnostics', '执行 Ping、TCP 端口检查和系统 DNS 解析。'],
    ['host.ai.chat', '管理 AI 提供商、模型、会话、附件和后台生成任务。'],
  ])('describes %s during installation', (permission, description) => {
    expect(permissionDescription(permission)).toBe(description);
  });

  it('discloses every clipboard data class available to an installed plugin', () => {
    const description = permissionDescription('host.clipboard.history');

    expect(description).toContain('文本');
    expect(description).toContain('图片');
    expect(description).toContain('文件路径');
  });

  it('keeps unknown future permissions explicit instead of hiding them', () => {
    expect(permissionDescription('host.future.capability')).toBe('应用请求此宿主能力。');
  });
});
