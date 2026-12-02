import { existsSync, readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';

const retiredFrontendPaths = [
  'src/components/network/DnsPane.vue',
  'src/components/network/NetworkTool.vue',
  'src/components/network/PingPane.vue',
  'src/components/network/PortPane.vue',
  'src/components/network/UrlPane.vue'
];

const retiredBackendPaths = [
  'src-tauri/src/network/commands.rs',
  'src-tauri/src/network/dns.rs',
  'src-tauri/src/network/mod.rs',
  'src-tauri/src/network/ping.rs',
  'src-tauri/src/network/port.rs'
];

describe('retired built-in Network contract', () => {
  it('keeps no built-in Network frontend files or route', () => {
    for (const path of retiredFrontendPaths) expect(existsSync(path), path).toBe(false);

    const app = readFileSync('src/App.vue', 'utf8');
    expect(app).not.toContain('NetworkTool');
    expect(app).not.toContain("selectedTool.id === 'network'");
  });

  it('keeps no built-in Network Rust runtime or Tauri commands', () => {
    for (const path of retiredBackendPaths) expect(existsSync(path), path).toBe(false);

    const lib = readFileSync('src-tauri/src/lib.rs', 'utf8');
    expect(lib).not.toContain('pub mod network');
    expect(lib).not.toContain('ping_host');
    expect(lib).not.toContain('check_ports');
    expect(lib).not.toContain('resolve_dns');
  });

  it('preserves the external Network Host and Catalog contract', () => {
    const host = readFileSync('src/components/plugins/pluginHost.ts', 'utf8');
    const service = readFileSync('src-tauri/src/plugin/http_service.rs', 'utf8');
    const packagePolicy = readFileSync('src-tauri/src/plugin/package.rs', 'utf8');
    const catalogPolicy = readFileSync('src-tauri/src/plugin/catalog.rs', 'utf8');
    const registry = readFileSync('.github/catalog/apps.json', 'utf8');

    expect(host).toContain("case 'host.network.diagnostics'");
    for (const method of ['network.ping', 'network.ports.check', 'network.dns.resolve']) {
      expect(host).toContain(`'${method}'`);
      expect(service).toContain(`"${method}"`);
    }
    expect(packagePolicy).toContain('host.network.diagnostics');
    expect(catalogPolicy).toContain('host.network.diagnostics');
    expect(registry).toContain('com.attson.network');
    expect(registry).toContain('attsontools/atnetwork');
  });
});
