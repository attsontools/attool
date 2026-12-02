import type { Tool } from './types/tool';

export const builtinTools: Tool[] = [
  { id: 'app-management', name: '应用管理', description: '安装、启停和卸载独立应用', status: 'ready', icon: 'apps', group: 'platform', source: 'platform' },
  { id: 'template', name: '主图模板', description: 'PSD 导入、字段替换、批量生成主图', status: 'ready', icon: 'layout', group: 'edit' },
];
