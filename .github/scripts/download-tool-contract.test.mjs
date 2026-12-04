import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';

describe('download tool Host and Catalog contract', () => {
  it('keeps one download tool registration with its compatible identity and permission', () => {
    const registry = JSON.parse(readFileSync('.github/catalog/apps.json', 'utf8'));
    const applications = registry.apps.filter((application) => application.appId === 'com.attson.aria2');

    expect(applications).toHaveLength(1);
    expect(applications[0]).toMatchObject({
      appId: 'com.attson.aria2',
      repository: 'attsontools/ataria2',
      artifactPrefix: 'AT.Aria2',
      name: '下载工具',
      permissions: ['host.theme.read', 'host.download.tasks']
    });
  });

  it('declares both exact download settings methods in the Host gateway', () => {
    const service = readFileSync('src-tauri/src/plugin/http_service.rs', 'utf8');

    expect(service).toContain('"download.settings.get"');
    expect(service).toContain('"download.settings.update"');
  });
});
