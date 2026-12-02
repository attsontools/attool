import assert from 'node:assert/strict';
import { createHash, generateKeyPairSync } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { readdirSync } from 'node:fs';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { describe, it } from 'node:test';

import { parseManifest } from '@attson/plugin-sdk';
import {
  signManifest,
  signTrustMetadata,
  verifyTrustMetadataSignature
} from '@attson/plugin-sdk/node';

import {
  createCatalog,
  inspectCodecPackage,
  inspectPluginPackage,
  loadCatalogApplication,
  loadCatalogApplicationBySlug,
  prepareCatalogRelease,
  prepareCatalogRenewal,
  renewCatalog,
  signCatalog,
  verifyCatalogState
} from './publish-catalog.mjs';

const generatedAt = '2026-11-11T00:00:00Z';
const expiresAt = '2026-11-18T00:00:00Z';
const version = '0.1.0-alpha.1';
const tagName = `v${version}`;
const catalogKeyId = 'catalog-2026-01';
const publisherKeyId = 'attson-codec-2026-01';
const textPublisherKeyId = 'attson-text-2026-01';
const httpPublisherKeyId = 'attson-http-2026-01';
const aria2PublisherKeyId = 'attson-aria2-2026-01';
const clipboardPublisherKeyId = 'attson-clipboard-2026-01';
const templatePublisherKeyId = 'attson-template-2026-01';
const videoPublisherKeyId = 'attson-video-2026-01';
const networkPublisherKeyId = 'attson-network-2026-01';
const aiPublisherKeyId = 'attson-ai-2026-01';
const codecApplication = await loadCatalogApplication('com.attson.codec');
const textApplication = await loadCatalogApplication('com.attson.text');
const httpApplication = await loadCatalogApplication('com.attson.http');
const aria2Application = await loadCatalogApplication('com.attson.aria2');
const clipboardApplication = await loadCatalogApplication('com.attson.clipboard');
const templateApplication = await loadCatalogApplication('com.attson.template');
const videoApplication = await loadCatalogApplication('com.attson.video');
const aiApplication = {
  appId: 'com.attson.ai',
  slug: 'ai',
  repository: 'attsontools/atai',
  artifactPrefix: 'AT.AI',
  name: 'AI 助手',
  description: 'OpenAI 兼容、Claude 与 Ollama 多模型对话',
  publisherId: 'com.attson',
  publisherKeySecret: 'ATAI_PUBLISHER_KEY_ID',
  icon: 'chat',
  hostApi: { min: '2.0.0', max: '2.x' },
  permissions: ['host.theme.read', 'host.ai.chat']
};

const root = {
  schemaVersion: 1,
  sequence: 1,
  issuedAt: '2026-11-01T00:00:00Z',
  expiresAt: '2027-11-01T00:00:00Z',
  catalogKeys: [trustKey(catalogKeyId)],
  publishers: [{
    publisherId: 'com.attson',
    name: 'Attson',
    keys: [
      trustKey(publisherKeyId),
      trustKey(textPublisherKeyId),
      trustKey(httpPublisherKeyId),
      trustKey(aria2PublisherKeyId),
      trustKey(clipboardPublisherKeyId),
      trustKey(templatePublisherKeyId),
      trustKey(videoPublisherKeyId),
      trustKey(networkPublisherKeyId),
      trustKey(aiPublisherKeyId)
    ]
  }]
};

const previousCatalog = {
  schemaVersion: 1,
  sequence: 7,
  generatedAt: '2026-11-10T00:00:00Z',
  expiresAt: '2026-11-17T00:00:00Z',
  signingKeyId: catalogKeyId,
  apps: [{
    appId: 'com.attson.codec',
    name: '编码转换',
    description: 'Base64、URL、Unicode、Hex、Hash 与 JWT',
    publisherId: 'com.attson',
    icon: 'codec',
    channels: {
      stable: {
        version: '0.1.0-alpha.0',
        publishedAt: '2026-11-10T00:00:00Z',
        notes: 'Initial release',
        publisherKeyId,
        hostApi: { min: '1.0.0', max: '1.x' },
        permissions: ['host.theme.read', 'host.file.save', 'host.notification.show'],
        artifacts: [artifact('linux', 'x86_64')]
      }
    }
  }]
};

describe('Catalog release generation', () => {
  it('pins the plugin SDK contract used by Catalog to an immutable commit', async () => {
    const packageJson = JSON.parse(await readFile('package.json', 'utf8'));
    const lockfile = await readFile('pnpm-lock.yaml', 'utf8');
    const dependency = packageJson.devDependencies['@attson/plugin-sdk'];

    assert.equal(
      dependency,
      'https://gh-proxy.com/https://github.com/attsontools/attool-plugin-sdk/archive/c037669a13b98c5d63c6f19c8ee846a63e40c688.tar.gz'
    );
    assert.ok(lockfile.includes(dependency));
    assert.ok(lockfile.includes('sha512-H78WBbirRQrgcQeiVwBVak8OahIJdoR8LUlMnMJUDwk/B+BGzYB5BYFGAfojgXznwLZdGmGqJmX4KTsxbD0w0A=='));
  });

  it('loads JSON release policy by app ID and slug', async () => {
    const expected = {
      appId: 'com.attson.json',
      slug: 'json',
      repository: 'attsontools/atjson',
      artifactPrefix: 'AT.JSON',
      name: 'JSON 工具',
      description: '格式化 / 查询 / 对比 / 转换',
      publisherId: 'com.attson',
      publisherKeySecret: 'ATJSON_PUBLISHER_KEY_ID',
      icon: 'code',
      hostApi: { min: '1.0.0', max: '1.x' },
      permissions: ['host.theme.read']
    };

    assert.deepEqual(await loadCatalogApplication('com.attson.json'), expected);
    assert.deepEqual(await loadCatalogApplicationBySlug('json'), expected);
  });

  it('loads Time release policy by app ID and slug', async () => {
    const expected = {
      appId: 'com.attson.time',
      slug: 'time',
      repository: 'attsontools/attime',
      artifactPrefix: 'AT.Time',
      name: '时间工具',
      description: '时间戳 / 时区 / Cron / Duration',
      publisherId: 'com.attson',
      publisherKeySecret: 'ATTIME_PUBLISHER_KEY_ID',
      icon: 'clock',
      hostApi: { min: '1.0.0', max: '1.x' },
      permissions: ['host.theme.read']
    };

    assert.deepEqual(await loadCatalogApplication('com.attson.time'), expected);
    assert.deepEqual(await loadCatalogApplicationBySlug('time'), expected);
  });

  it('loads Generator release policy by app ID and slug', async () => {
    const expected = {
      appId: 'com.attson.generator',
      slug: 'generator',
      repository: 'attsontools/atgenerator',
      artifactPrefix: 'AT.Generator',
      name: '生成器',
      description: '密码 / UUID / QR / Lorem / 假数据 / 骰子',
      publisherId: 'com.attson',
      publisherKeySecret: 'ATGENERATOR_PUBLISHER_KEY_ID',
      icon: 'dice',
      hostApi: { min: '1.0.0', max: '1.x' },
      permissions: ['host.theme.read', 'host.file.save']
    };

    assert.deepEqual(await loadCatalogApplication('com.attson.generator'), expected);
    assert.deepEqual(await loadCatalogApplicationBySlug('generator'), expected);
  });

  it('loads Text release policy from the versioned application registry', async () => {
    const application = await loadCatalogApplication('com.attson.text');

    assert.deepEqual(application, {
      appId: 'com.attson.text',
      slug: 'text',
      repository: 'attsontools/attext',
      artifactPrefix: 'AT.Text',
      name: '文本工具',
      description: '整理 / 排序 / 大小写 / 拆合 / 抽取 / 对比',
      publisherId: 'com.attson',
      publisherKeySecret: 'ATTEXT_PUBLISHER_KEY_ID',
      icon: 'type',
      hostApi: { min: '1.0.0', max: '1.x' },
      permissions: ['host.theme.read']
    });
  });

  it('loads HTTP Host API 2.x release policy from the application registry', async () => {
    const expected = {
      appId: 'com.attson.http',
      slug: 'http',
      repository: 'attsontools/athttp',
      artifactPrefix: 'AT.HTTP',
      name: 'HTTP 请求',
      description: 'HTTP、SSE 与 WebSocket 调试',
      publisherId: 'com.attson',
      publisherKeySecret: 'ATHTTP_PUBLISHER_KEY_ID',
      icon: 'http',
      hostApi: { min: '2.0.0', max: '2.x' },
      permissions: [
        'host.theme.read',
        'host.file.save',
        'host.http.request',
        'host.http.stream',
        'host.http.data'
      ]
    };

    assert.deepEqual(httpApplication, expected);
    assert.deepEqual(await loadCatalogApplicationBySlug('http'), expected);
  });

  it('loads Aria2 Host API 2.x release policy from the application registry', async () => {
    const expected = {
      appId: 'com.attson.aria2',
      slug: 'aria2',
      repository: 'attsontools/ataria2',
      artifactPrefix: 'AT.Aria2',
      name: 'Aria2 下载',
      description: '多连接下载与任务历史',
      publisherId: 'com.attson',
      publisherKeySecret: 'ATARIA2_PUBLISHER_KEY_ID',
      icon: 'download',
      hostApi: { min: '2.0.0', max: '2.x' },
      permissions: ['host.theme.read', 'host.download.tasks']
    };

    assert.deepEqual(await loadCatalogApplication('com.attson.aria2'), expected);
    assert.deepEqual(await loadCatalogApplicationBySlug('aria2'), expected);
  });

  it('loads Clipboard Host API 2.x release policy from the application registry', async () => {
    const expected = {
      appId: 'com.attson.clipboard',
      slug: 'clipboard',
      repository: 'attsontools/atclipboard',
      artifactPrefix: 'AT.Clipboard',
      name: '剪贴板',
      description: '后台剪贴板历史、快捷面板与内容恢复',
      publisherId: 'com.attson',
      publisherKeySecret: 'ATCLIPBOARD_PUBLISHER_KEY_ID',
      icon: 'clipboard',
      hostApi: { min: '2.0.0', max: '2.x' },
      permissions: [
        'host.theme.read',
        'host.ui.auxiliary',
        'host.clipboard.history'
      ]
    };

    assert.deepEqual(clipboardApplication, expected);
    assert.deepEqual(await loadCatalogApplicationBySlug('clipboard'), expected);
  });

  it('loads Template Host API 2.x release policy from the application registry', async () => {
    const expected = {
      appId: 'com.attson.template',
      slug: 'template',
      repository: 'attsontools/attemplate',
      artifactPrefix: 'AT.Template',
      name: '主图模板',
      description: 'PSD 导入、画布编辑与批量主图生成',
      publisherId: 'com.attson',
      publisherKeySecret: 'ATTEMPLATE_PUBLISHER_KEY_ID',
      icon: 'layout',
      hostApi: { min: '2.0.0', max: '2.x' },
      permissions: ['host.theme.read', 'host.template.project']
    };

    assert.deepEqual(await loadCatalogApplication('com.attson.template'), expected);
    assert.deepEqual(await loadCatalogApplicationBySlug('template'), expected);
  });

  it('loads Video Host API 2.x release policy from the application registry', async () => {
    const expected = {
      appId: 'com.attson.video',
      slug: 'video',
      repository: 'attsontools/atvideo',
      artifactPrefix: 'AT.Video',
      name: '视频链接抽取',
      description: '抖音、小红书、B 站与 YouTube 链接抽取',
      publisherId: 'com.attson',
      publisherKeySecret: 'ATVIDEO_PUBLISHER_KEY_ID',
      icon: 'video',
      hostApi: { min: '2.0.0', max: '2.x' },
      permissions: [
        'host.theme.read',
        'host.video.extract',
        'host.clipboard.write',
        'host.external.open',
        'host.app.activate'
      ]
    };

    assert.deepEqual(await loadCatalogApplication('com.attson.video'), expected);
    assert.deepEqual(await loadCatalogApplicationBySlug('video'), expected);
  });

  it('loads the production Image release policy by app ID and slug', async () => {
    const expected = {
      appId: 'com.attson.image',
      slug: 'image',
      repository: 'attsontools/atimage',
      artifactPrefix: 'AT.Image',
      name: 'AT.Image',
      description: '截图 / 录屏 / 标注 / 压缩 / 转换 / OCR',
      publisherId: 'com.attson',
      publisherKeySecret: 'ATIMAGE_PUBLISHER_KEY_ID',
      icon: 'image',
      hostApi: { min: '2.0.0', max: '2.x' },
      permissions: [
        'host.theme.read',
        'host.ui.auxiliary',
        'host.ui.shortcuts',
        'host.image.process',
        'host.image.capture'
      ]
    };

    assert.deepEqual(await loadCatalogApplication('com.attson.image'), expected);
    assert.deepEqual(await loadCatalogApplicationBySlug('image'), expected);
  });

  it('loads Network Host API 2.x release policy and its Publisher contract', async () => {
    const expected = {
      appId: 'com.attson.network',
      slug: 'network',
      repository: 'attsontools/atnetwork',
      artifactPrefix: 'AT.Network',
      name: '网络工具',
      description: 'URL 分析 / Ping / 端口检查 / DNS',
      publisherId: 'com.attson',
      publisherKeySecret: 'ATNETWORK_PUBLISHER_KEY_ID',
      icon: 'wifi',
      hostApi: { min: '2.0.0', max: '2.x' },
      permissions: ['host.theme.read', 'host.network.diagnostics']
    };

    assert.deepEqual(await loadCatalogApplication('com.attson.network'), expected);
    assert.deepEqual(await loadCatalogApplicationBySlug('network'), expected);
  });

  it('creates the Network release contract for all five supported targets', async () => {
    const application = await loadCatalogApplication('com.attson.network');
    const catalog = createCatalog({
      root,
      previousCatalog,
      application,
      release: networkRelease(),
      catalogKeyId,
      publisherKeyId: networkPublisherKeyId,
      generatedAt,
      expiresAt
    });

    assert.deepEqual(
      catalog.apps.at(-1).channels.stable.artifacts.map(({ os, arch }) => `${os}/${arch}`),
      ['linux/aarch64', 'linux/x86_64', 'macos/aarch64', 'macos/x86_64', 'windows/x86_64']
    );
  });

  it('loads AI Host API 2.x release policy and its Publisher contract', async () => {
    assert.deepEqual(await loadCatalogApplication('com.attson.ai'), aiApplication);
    assert.deepEqual(await loadCatalogApplicationBySlug('ai'), aiApplication);
  });

  it('creates the AI release contract for all five supported targets', async () => {
    const application = await loadCatalogApplication('com.attson.ai');
    const catalog = createCatalog({
      root,
      previousCatalog,
      application,
      release: aiRelease(),
      catalogKeyId,
      publisherKeyId: aiPublisherKeyId,
      generatedAt,
      expiresAt
    });

    assert.deepEqual(
      catalog.apps.at(-1).channels.stable.artifacts.map(({ os, arch }) => `${os}/${arch}`),
      ['linux/aarch64', 'linux/x86_64', 'macos/aarch64', 'macos/x86_64', 'windows/x86_64']
    );
  });

  it('rejects ambiguous or out-of-scope application registry entries', async () => {
    const directory = await mkdtemp(path.join(tmpdir(), 'attool-application-registry-'));
    const registryPath = path.join(directory, 'apps.json');
    try {
      await writeFile(registryPath, JSON.stringify({
        schemaVersion: 1,
        apps: [
          codecApplication,
          {
            ...codecApplication,
            appId: 'com.attson.other',
            repository: 'example/other'
          }
        ]
      }));

      await assert.rejects(
        () => loadCatalogApplication('com.attson.other', registryPath),
        /official attsontools repository/
      );

      await writeFile(registryPath, JSON.stringify({
        schemaVersion: 1,
        apps: [
          codecApplication,
          {
            ...codecApplication,
            appId: 'com.attson.other',
            repository: 'attsontools/atother'
          }
        ]
      }));
      await assert.rejects(
        () => loadCatalogApplication('com.attson.other', registryPath),
        /duplicate slugs/
      );
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });

  it('creates the next signed-release payload from all five immutable Codec assets', () => {
    const catalog = createCatalog({
      root,
      previousCatalog,
      application: codecApplication,
      release: release(),
      catalogKeyId,
      publisherKeyId,
      generatedAt,
      expiresAt
    });

    assert.equal(catalog.sequence, 8);
    assert.equal(catalog.signingKeyId, catalogKeyId);
    assert.equal(catalog.apps[0].name, '编码转换');
    assert.equal(catalog.apps[0].channels.stable.version, version);
    assert.deepEqual(
      catalog.apps[0].channels.stable.artifacts.map(({ os, arch }) => `${os}/${arch}`),
      ['linux/aarch64', 'linux/x86_64', 'macos/aarch64', 'macos/x86_64', 'windows/x86_64']
    );
  });

  it('adds Text without changing the existing Codec application', async () => {
    const application = await loadCatalogApplication('com.attson.text');
    const catalog = createCatalog({
      root,
      previousCatalog,
      application,
      release: textRelease(),
      catalogKeyId,
      publisherKeyId: textPublisherKeyId,
      generatedAt,
      expiresAt
    });

    assert.equal(catalog.sequence, previousCatalog.sequence + 1);
    assert.deepEqual(catalog.apps[0], previousCatalog.apps[0]);
    assert.deepEqual(catalog.apps[1], {
      appId: 'com.attson.text',
      name: '文本工具',
      description: '整理 / 排序 / 大小写 / 拆合 / 抽取 / 对比',
      publisherId: 'com.attson',
      icon: 'type',
      channels: {
        stable: {
          version,
          publishedAt: '2026-11-11T00:00:00Z',
          notes: 'Text production drill',
          publisherKeyId: textPublisherKeyId,
          hostApi: { min: '1.0.0', max: '1.x' },
          permissions: ['host.theme.read'],
          artifacts: [
            textArtifact('linux', 'aarch64'),
            textArtifact('linux', 'x86_64'),
            textArtifact('macos', 'aarch64'),
            textArtifact('macos', 'x86_64'),
            textArtifact('windows', 'x86_64')
          ]
        }
      }
    });
  });

  it('renews Catalog metadata without changing the published applications', () => {
    const catalog = renewCatalog({
      root,
      previousCatalog,
      catalogKeyId,
      generatedAt,
      expiresAt
    });

    assert.equal(catalog.sequence, 8);
    assert.equal(catalog.generatedAt, generatedAt);
    assert.equal(catalog.expiresAt, expiresAt);
    assert.equal(catalog.signingKeyId, catalogKeyId);
    assert.deepEqual(catalog.apps, previousCatalog.apps);
  });

  it('rejects a Catalog renewal that moves time backward or does not extend expiry', () => {
    assert.throws(
      () => renewCatalog({
        root,
        previousCatalog,
        catalogKeyId,
        generatedAt: '2026-11-09T00:00:00Z',
        expiresAt
      }),
      /generatedAt must be later/
    );
    assert.throws(
      () => renewCatalog({
        root,
        previousCatalog,
        catalogKeyId,
        generatedAt,
        expiresAt: previousCatalog.expiresAt
      }),
      /expiresAt must be later/
    );

    const retiredRoot = structuredClone(root);
    retiredRoot.catalogKeys[0].status = 'retired';
    assert.throws(
      () => renewCatalog({
        root: retiredRoot,
        previousCatalog,
        catalogKeyId,
        generatedAt,
        expiresAt
      }),
      /active Catalog signing key/
    );
  });

  it('rejects incomplete, mutable, stale, or untrusted releases', () => {
    const incomplete = release();
    incomplete.assets.pop();
    assert.throws(
      () => createCatalog({ root, previousCatalog, application: codecApplication, release: incomplete, catalogKeyId, publisherKeyId, generatedAt, expiresAt }),
      /exactly the five supported plugin targets/
    );

    const redirected = release();
    redirected.assets[0].url = 'https://example.com/AT.Codec.atpkg';
    assert.throws(
      () => createCatalog({ root, previousCatalog, application: codecApplication, release: redirected, catalogKeyId, publisherKeyId, generatedAt, expiresAt }),
      /immutable attsontools\/atcodec Release URL/
    );

    assert.throws(
      () => createCatalog({
        root,
        previousCatalog: {
          ...previousCatalog,
          apps: [{
            ...previousCatalog.apps[0],
            channels: { stable: { ...previousCatalog.apps[0].channels.stable, version } }
          }]
        },
        application: codecApplication,
        release: release(),
        catalogKeyId,
        publisherKeyId,
        generatedAt,
        expiresAt
      }),
      /strictly newer/
    );

    const retiredRoot = structuredClone(root);
    retiredRoot.catalogKeys[0].status = 'retired';
    assert.throws(
      () => createCatalog({ root: retiredRoot, previousCatalog, application: codecApplication, release: release(), catalogKeyId, publisherKeyId, generatedAt, expiresAt }),
      /active Catalog signing key/
    );
  });

  it('signs only with the Catalog private key delegated by Root', () => {
    const catalogKeys = generateKeyPairSync('ed25519');
    const signingRoot = structuredClone(root);
    signingRoot.catalogKeys[0].publicKey = rawPublicKey(catalogKeys.publicKey);
    const catalog = createCatalog({
      root: signingRoot,
      previousCatalog,
      application: codecApplication,
      release: release(),
      catalogKeyId,
      publisherKeyId,
      generatedAt,
      expiresAt
    });

    const signature = signCatalog({
      root: signingRoot,
      catalog,
      privateKey: catalogKeys.privateKey
    });
    assert.equal(
      verifyTrustMetadataSignature(catalog, signature, catalogKeys.publicKey),
      true
    );

    const unrelated = generateKeyPairSync('ed25519');
    assert.throws(
      () => signCatalog({ root: signingRoot, catalog, privateKey: unrelated.privateKey }),
      /does not match Root key/
    );
  });

  it('inspects a Codec package before admitting it to Catalog', async () => {
    const directory = await mkdtemp(path.join(tmpdir(), 'attool-catalog-test-'));
    const publisherKeys = generateKeyPairSync('ed25519');
    const packageRoot = structuredClone(root);
    packageRoot.publishers[0].keys[0].publicKey = rawPublicKey(publisherKeys.publicKey);
    try {
      const packagePath = await createPluginPackage(directory, publisherKeys.privateKey);
      const inspected = await inspectCodecPackage({
        packagePath,
        root: packageRoot,
        publishedAt: generatedAt,
        expectedVersion: version,
        expectedPublisherKeyId: publisherKeyId
      });

      assert.deepEqual(
        { os: inspected.os, arch: inspected.arch, size: inspected.size },
        { os: 'linux', arch: 'x86_64', size: (await readFile(packagePath)).byteLength }
      );
      assert.match(inspected.sha256, /^[a-f0-9]{64}$/);

      await rm(packagePath, { force: true });
      zipPackageWithDuplicate(path.join(directory, 'stage'), packagePath);
      await assert.rejects(
        () => inspectCodecPackage({
          packagePath,
          root: packageRoot,
          publishedAt: generatedAt,
          expectedVersion: version,
          expectedPublisherKeyId: publisherKeyId
        }),
        /duplicate entry/
      );

      await writeFile(path.join(directory, 'stage', 'manifest.sig'), 'invalid\n');
      await rm(packagePath, { force: true });
      zipPackage(path.join(directory, 'stage'), packagePath);
      await assert.rejects(
        () => inspectCodecPackage({
          packagePath,
          root: packageRoot,
          publishedAt: generatedAt,
          expectedVersion: version,
          expectedPublisherKeyId: publisherKeyId
        }),
        /manifest signature is invalid/
      );
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });

  it('inspects a Text package using its independent identity and permissions', async () => {
    const directory = await mkdtemp(path.join(tmpdir(), 'attool-text-catalog-test-'));
    const publisherKeys = generateKeyPairSync('ed25519');
    const packageRoot = structuredClone(root);
    packageRoot.publishers[0].keys[1].publicKey = rawPublicKey(publisherKeys.publicKey);
    try {
      const packagePath = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        {
          application: textApplication,
          publisherKeyId: textPublisherKeyId
        }
      );
      const inspected = await inspectPluginPackage({
        packagePath,
        application: textApplication,
        root: packageRoot,
        publishedAt: generatedAt,
        expectedVersion: version,
        expectedPublisherKeyId: textPublisherKeyId
      });

      assert.equal(inspected.manifest.appId, 'com.attson.text');
      assert.deepEqual(inspected.manifest.permissions, ['host.theme.read']);
      assert.equal(inspected.fileName, `AT.Text_${version}_linux_x86_64.atpkg`);
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });

  it('inspects an HTTP package with its signed native service contract', async () => {
    const directory = await mkdtemp(path.join(tmpdir(), 'attool-http-catalog-test-'));
    const publisherKeys = generateKeyPairSync('ed25519');
    const packageRoot = structuredClone(root);
    packageRoot.publishers[0].keys[2].publicKey = rawPublicKey(publisherKeys.publicKey);
    try {
      const packagePath = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        {
          application: httpApplication,
          publisherKeyId: httpPublisherKeyId
        }
      );
      const inspected = await inspectPluginPackage({
        packagePath,
        application: httpApplication,
        root: packageRoot,
        publishedAt: generatedAt,
        expectedVersion: version,
        expectedPublisherKeyId: httpPublisherKeyId
      });

      assert.equal(inspected.manifest.hostApi.max, '2.x');
      assert.deepEqual(inspected.manifest.nativeService, {
        entry: 'native/athttp-service',
        version,
        sha256: inspected.manifest.files['native/athttp-service'],
        protocolVersion: 1
      });
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });

  it('requires the signed Clipboard service and auxiliary window layout', async () => {
    const directory = await mkdtemp(path.join(tmpdir(), 'attool-clipboard-catalog-test-'));
    const publisherKeys = generateKeyPairSync('ed25519');
    const packageRoot = structuredClone(root);
    packageRoot.publishers[0].keys[4].publicKey = rawPublicKey(publisherKeys.publicKey);
    try {
      const packagePath = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        {
          application: clipboardApplication,
          publisherKeyId: clipboardPublisherKeyId
        }
      );
      const inspected = await inspectPluginPackage({
        packagePath,
        application: clipboardApplication,
        root: packageRoot,
        publishedAt: generatedAt,
        expectedVersion: version,
        expectedPublisherKeyId: clipboardPublisherKeyId
      });

      assert.deepEqual(inspected.manifest.nativeService, {
        entry: 'native/atclipboard-service',
        version,
        sha256: inspected.manifest.files['native/atclipboard-service'],
        protocolVersion: 1,
        lifecycle: 'background'
      });
      assert.deepEqual(inspected.manifest.ui.windows, {
        history: { entry: 'ui/history.html', presentation: 'bottomPanel' },
        preview: { entry: 'ui/preview.html', presentation: 'centeredDialog' }
      });

      const incompletePackage = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        {
          application: clipboardApplication,
          publisherKeyId: clipboardPublisherKeyId,
          omitFile: 'LICENSE'
        }
      );
      await assert.rejects(
        () => inspectPluginPackage({
          packagePath: incompletePackage,
          application: clipboardApplication,
          root: packageRoot,
          publishedAt: generatedAt,
          expectedVersion: version,
          expectedPublisherKeyId: clipboardPublisherKeyId
        }),
        /Clipboard package files/
      );
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });

  it('requires the signed Aria2 service, runtime, and license layout', async () => {
    const directory = await mkdtemp(path.join(tmpdir(), 'attool-aria2-catalog-test-'));
    const publisherKeys = generateKeyPairSync('ed25519');
    const packageRoot = structuredClone(root);
    packageRoot.publishers[0].keys[3].publicKey = rawPublicKey(publisherKeys.publicKey);
    try {
      const packagePath = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        {
          application: aria2Application,
          publisherKeyId: aria2PublisherKeyId
        }
      );
      const inspected = await inspectPluginPackage({
        packagePath,
        application: aria2Application,
        root: packageRoot,
        publishedAt: generatedAt,
        expectedVersion: version,
        expectedPublisherKeyId: aria2PublisherKeyId
      });

      assert.equal(inspected.manifest.nativeService.entry, 'native/ataria2-service');
      assert.deepEqual(Object.keys(inspected.manifest.files).sort(), [
        'LICENSE',
        'licenses/aria2-COPYING',
        'licenses/aria2-LICENSE.OpenSSL',
        'native/aria2c',
        'native/ataria2-service',
        'ui/assets/app.js',
        'ui/index.html'
      ]);

      const incompletePackage = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        {
          application: aria2Application,
          publisherKeyId: aria2PublisherKeyId,
          omitFile: 'licenses/aria2-LICENSE.OpenSSL'
        }
      );
      await assert.rejects(
        () => inspectPluginPackage({
          packagePath: incompletePackage,
          application: aria2Application,
          root: packageRoot,
          publishedAt: generatedAt,
          expectedVersion: version,
          expectedPublisherKeyId: aria2PublisherKeyId
        }),
        /Aria2 package files/
      );
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });

  it('requires Windows Aria2 executables and the OpenSSL notice', async () => {
    const directory = await mkdtemp(path.join(tmpdir(), 'attool-aria2-windows-catalog-test-'));
    const publisherKeys = generateKeyPairSync('ed25519');
    const packageRoot = structuredClone(root);
    packageRoot.publishers[0].keys[3].publicKey = rawPublicKey(publisherKeys.publicKey);
    try {
      const packagePath = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'windows',
        'x86_64',
        {
          application: aria2Application,
          publisherKeyId: aria2PublisherKeyId
        }
      );
      const inspected = await inspectPluginPackage({
        packagePath,
        application: aria2Application,
        root: packageRoot,
        publishedAt: generatedAt,
        expectedVersion: version,
        expectedPublisherKeyId: aria2PublisherKeyId
      });

      assert.equal(inspected.manifest.nativeService.entry, 'native/ataria2-service.exe');
      assert.ok(inspected.manifest.files['native/aria2c.exe']);
      assert.ok(inspected.manifest.files['licenses/aria2-LICENSE.OpenSSL']);

      const incompletePackage = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'windows',
        'x86_64',
        {
          application: aria2Application,
          publisherKeyId: aria2PublisherKeyId,
          omitFile: 'licenses/aria2-LICENSE.OpenSSL'
        }
      );
      await assert.rejects(
        () => inspectPluginPackage({
          packagePath: incompletePackage,
          application: aria2Application,
          root: packageRoot,
          publishedAt: generatedAt,
          expectedVersion: version,
          expectedPublisherKeyId: aria2PublisherKeyId
        }),
        /Aria2 package files/
      );
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });

  it('requires the signed Template service and PSD bridge layout', async () => {
    const directory = await mkdtemp(path.join(tmpdir(), 'attool-template-catalog-test-'));
    const publisherKeys = generateKeyPairSync('ed25519');
    const packageRoot = structuredClone(root);
    packageRoot.publishers[0].keys[5].publicKey = rawPublicKey(publisherKeys.publicKey);
    const inspect = (packagePath) => inspectPluginPackage({
      packagePath,
      application: templateApplication,
      root: packageRoot,
      publishedAt: generatedAt,
      expectedVersion: version,
      expectedPublisherKeyId: templatePublisherKeyId
    });
    try {
      const packagePath = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        { application: templateApplication, publisherKeyId: templatePublisherKeyId }
      );
      const inspected = await inspect(packagePath);
      assert.equal(inspected.manifest.nativeService.entry, 'native/attemplate-service');
      assert.deepEqual(Object.keys(inspected.manifest.files).sort(), [
        'LICENSE',
        'THIRD_PARTY_NOTICES.md',
        'licenses/Pillow-HPND.txt',
        'licenses/PyInstaller-GPL-2.0-or-later-with-bootloader-exception.txt',
        'licenses/psd-tools-MIT.txt',
        'native/attemplate-service',
        'native/psd-bridge',
        'ui/assets/app.js',
        'ui/index.html'
      ]);

      const missingRuntime = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        {
          application: templateApplication,
          publisherKeyId: templatePublisherKeyId,
          omitFile: 'native/psd-bridge'
        }
      );
      await assert.rejects(() => inspect(missingRuntime), /Template package files/);

      const extraNative = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        {
          application: templateApplication,
          publisherKeyId: templatePublisherKeyId,
          extraFile: 'native/yt_dlp'
        }
      );
      await assert.rejects(() => inspect(extraNative), /Template package files/);

      const wrongEntry = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        {
          application: templateApplication,
          publisherKeyId: templatePublisherKeyId,
          serviceEntryOverride: 'native/athttp-service'
        }
      );
      await assert.rejects(() => inspect(wrongEntry), /Template native service entry/);
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });

  it('requires the signed Video service and complete parsing runtime layout', async () => {
    const directory = await mkdtemp(path.join(tmpdir(), 'attool-video-catalog-test-'));
    const publisherKeys = generateKeyPairSync('ed25519');
    const packageRoot = structuredClone(root);
    packageRoot.publishers[0].keys[6].publicKey = rawPublicKey(publisherKeys.publicKey);
    const inspect = (packagePath) => inspectPluginPackage({
      packagePath,
      application: videoApplication,
      root: packageRoot,
      publishedAt: generatedAt,
      expectedVersion: version,
      expectedPublisherKeyId: videoPublisherKeyId
    });
    try {
      const packagePath = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        { application: videoApplication, publisherKeyId: videoPublisherKeyId }
      );
      const inspected = await inspect(packagePath);
      assert.equal(inspected.manifest.nativeService.entry, 'native/atvideo-service');
      assert.deepEqual(Object.keys(inspected.manifest.files).sort(), [
        'LICENSE',
        'THIRD_PARTY_NOTICES.md',
        'licenses/QuickJS-ng-MIT.txt',
        'licenses/yt-dlp-UNLICENSE.txt',
        'licenses/yt-dlp-ejs-LICENSE.txt',
        'native/atvideo-service',
        'native/qjs',
        'native/youtube-bridge',
        'runtime-manifest.json',
        'ui/assets/app.js',
        'ui/index.html'
      ]);

      const missingRuntime = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        {
          application: videoApplication,
          publisherKeyId: videoPublisherKeyId,
          omitFile: 'native/qjs'
        }
      );
      await assert.rejects(() => inspect(missingRuntime), /Video package files/);

      const extraNative = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        {
          application: videoApplication,
          publisherKeyId: videoPublisherKeyId,
          extraFile: 'native/ffmpeg'
        }
      );
      await assert.rejects(() => inspect(extraNative), /Video package files/);

      const wrongEntry = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        {
          application: videoApplication,
          publisherKeyId: videoPublisherKeyId,
          serviceEntryOverride: 'native/athttp-service'
        }
      );
      await assert.rejects(() => inspect(wrongEntry), /Video native service entry/);

      const windowsPackage = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'windows',
        'x86_64',
        { application: videoApplication, publisherKeyId: videoPublisherKeyId }
      );
      const windows = await inspect(windowsPackage);
      assert.equal(windows.manifest.nativeService.entry, 'native/atvideo-service.exe');
      assert.ok(windows.manifest.files['native/youtube-bridge.exe']);
      assert.ok(windows.manifest.files['native/qjs.exe']);
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });

  it('requires only the signed Network service and application payload', async () => {
    const application = await loadCatalogApplication('com.attson.network');
    const directory = await mkdtemp(path.join(tmpdir(), 'attool-network-catalog-test-'));
    const publisherKeys = generateKeyPairSync('ed25519');
    const packageRoot = structuredClone(root);
    packageRoot.publishers[0].keys[7].publicKey = rawPublicKey(publisherKeys.publicKey);
    const inspect = (packagePath) => inspectPluginPackage({
      packagePath,
      application,
      root: packageRoot,
      publishedAt: generatedAt,
      expectedVersion: version,
      expectedPublisherKeyId: networkPublisherKeyId
    });
    try {
      const packagePath = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        { application, publisherKeyId: networkPublisherKeyId }
      );
      const inspected = await inspect(packagePath);
      assert.equal(inspected.manifest.nativeService.entry, 'native/atnetwork-service');
      assert.deepEqual(Object.keys(inspected.manifest.files).sort(), [
        'LICENSE',
        'THIRD_PARTY_NOTICES.md',
        'native/atnetwork-service',
        'ui/assets/app.js',
        'ui/index.html'
      ]);

      const extraNative = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        {
          application,
          publisherKeyId: networkPublisherKeyId,
          extraFile: 'native/ping'
        }
      );
      await assert.rejects(() => inspect(extraNative), /Network package files/);

      const wrongEntry = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        {
          application,
          publisherKeyId: networkPublisherKeyId,
          serviceEntryOverride: 'native/athttp-service'
        }
      );
      await assert.rejects(() => inspect(wrongEntry), /Network native service entry/);

      const windowsPackage = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'windows',
        'x86_64',
        { application, publisherKeyId: networkPublisherKeyId }
      );
      const windows = await inspect(windowsPackage);
      assert.equal(windows.manifest.nativeService.entry, 'native/atnetwork-service.exe');
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });

  it('requires the signed background AI service and exact application payload', async () => {
    const application = await loadCatalogApplication('com.attson.ai');
    const directory = await mkdtemp(path.join(tmpdir(), 'attool-ai-catalog-test-'));
    const publisherKeys = generateKeyPairSync('ed25519');
    const packageRoot = structuredClone(root);
    packageRoot.publishers[0].keys[8].publicKey = rawPublicKey(publisherKeys.publicKey);
    const inspect = (packagePath) => inspectPluginPackage({
      packagePath,
      application,
      root: packageRoot,
      publishedAt: generatedAt,
      expectedVersion: version,
      expectedPublisherKeyId: aiPublisherKeyId
    });
    try {
      const packagePath = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        { application, publisherKeyId: aiPublisherKeyId }
      );
      const inspected = await inspect(packagePath);
      assert.equal(inspected.manifest.nativeService.entry, 'native/atai-service');
      assert.equal(inspected.manifest.nativeService.lifecycle, 'background');
      assert.deepEqual(Object.keys(inspected.manifest.files).sort(), [
        'LICENSE',
        'THIRD_PARTY_NOTICES.md',
        'native/atai-service',
        'ui/assets/app.js',
        'ui/index.html'
      ]);

      const extraNative = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        {
          application,
          publisherKeyId: aiPublisherKeyId,
          extraFile: 'native/model-runner'
        }
      );
      await assert.rejects(() => inspect(extraNative), /AI package files/);

      const wrongEntry = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'linux',
        'x86_64',
        {
          application,
          publisherKeyId: aiPublisherKeyId,
          serviceEntryOverride: 'native/athttp-service'
        }
      );
      await assert.rejects(() => inspect(wrongEntry), /AI native service entry/);

      const windowsPackage = await createPluginPackage(
        directory,
        publisherKeys.privateKey,
        'windows',
        'x86_64',
        { application, publisherKeyId: aiPublisherKeyId }
      );
      const windows = await inspect(windowsPackage);
      assert.equal(windows.manifest.nativeService.entry, 'native/atai-service.exe');
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });

  it('prepares a Video Catalog release from five signed service and runtime packages', async () => {
    const directory = await mkdtemp(path.join(tmpdir(), 'attool-video-release-test-'));
    const rootKeys = generateKeyPairSync('ed25519');
    const catalogKeys = generateKeyPairSync('ed25519');
    const publisherKeys = generateKeyPairSync('ed25519');
    const signedRoot = structuredClone(root);
    signedRoot.catalogKeys[0].publicKey = rawPublicKey(catalogKeys.publicKey);
    signedRoot.publishers[0].keys[6].publicKey = rawPublicKey(publisherKeys.publicKey);
    try {
      const assets = [];
      for (const [os, arch] of [
        ['linux', 'aarch64'],
        ['linux', 'x86_64'],
        ['macos', 'aarch64'],
        ['macos', 'x86_64'],
        ['windows', 'x86_64']
      ]) {
        const packagePath = await createPluginPackage(
          directory,
          publisherKeys.privateKey,
          os,
          arch,
          { application: videoApplication, publisherKeyId: videoPublisherKeyId }
        );
        const fileName = path.basename(packagePath);
        assets.push({
          fileName,
          size: (await readFile(packagePath)).byteLength,
          url: `https://github.com/attsontools/atvideo/releases/download/${tagName}/${fileName}`
        });
      }

      const prepared = await prepareCatalogRelease({
        root: signedRoot,
        rootSignature: signTrustMetadata(signedRoot, rootKeys.privateKey),
        rootPublicKey: rawPublicKey(rootKeys.publicKey),
        previousCatalog,
        previousCatalogSignature: signTrustMetadata(previousCatalog, catalogKeys.privateKey),
        application: videoApplication,
        release: { tagName, publishedAt: generatedAt, notes: 'Video production drill', assets },
        assetDirectory: directory,
        catalogKeyId,
        catalogPrivateKey: catalogKeys.privateKey,
        publisherKeyId: videoPublisherKeyId,
        generatedAt,
        expiresAt
      });

      const application = prepared.catalog.apps.find((app) => app.appId === 'com.attson.video');
      assert.equal(application.channels.stable.version, version);
      assert.deepEqual(
        application.channels.stable.artifacts.map(({ os, arch }) => `${os}/${arch}`),
        ['linux/aarch64', 'linux/x86_64', 'macos/aarch64', 'macos/x86_64', 'windows/x86_64']
      );
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });

  it('prepares a Template Catalog release from five signed service and PSD packages', async () => {
    const directory = await mkdtemp(path.join(tmpdir(), 'attool-template-release-test-'));
    const rootKeys = generateKeyPairSync('ed25519');
    const catalogKeys = generateKeyPairSync('ed25519');
    const publisherKeys = generateKeyPairSync('ed25519');
    const signedRoot = structuredClone(root);
    signedRoot.catalogKeys[0].publicKey = rawPublicKey(catalogKeys.publicKey);
    signedRoot.publishers[0].keys[5].publicKey = rawPublicKey(publisherKeys.publicKey);
    try {
      const assets = [];
      for (const [os, arch] of [
        ['linux', 'aarch64'],
        ['linux', 'x86_64'],
        ['macos', 'aarch64'],
        ['macos', 'x86_64'],
        ['windows', 'x86_64']
      ]) {
        const packagePath = await createPluginPackage(
          directory,
          publisherKeys.privateKey,
          os,
          arch,
          { application: templateApplication, publisherKeyId: templatePublisherKeyId }
        );
        const fileName = path.basename(packagePath);
        assets.push({
          fileName,
          size: (await readFile(packagePath)).byteLength,
          url: `https://github.com/attsontools/attemplate/releases/download/${tagName}/${fileName}`
        });
      }

      const prepared = await prepareCatalogRelease({
        root: signedRoot,
        rootSignature: signTrustMetadata(signedRoot, rootKeys.privateKey),
        rootPublicKey: rawPublicKey(rootKeys.publicKey),
        previousCatalog,
        previousCatalogSignature: signTrustMetadata(previousCatalog, catalogKeys.privateKey),
        application: templateApplication,
        release: { tagName, publishedAt: generatedAt, notes: 'Template production drill', assets },
        assetDirectory: directory,
        catalogKeyId,
        catalogPrivateKey: catalogKeys.privateKey,
        publisherKeyId: templatePublisherKeyId,
        generatedAt,
        expiresAt
      });

      const application = prepared.catalog.apps.find((app) => app.appId === 'com.attson.template');
      assert.equal(application.channels.stable.version, version);
      assert.deepEqual(
        application.channels.stable.artifacts.map(({ os, arch }) => `${os}/${arch}`),
        ['linux/aarch64', 'linux/x86_64', 'macos/aarch64', 'macos/x86_64', 'windows/x86_64']
      );
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });

  it('verifies the offline Root and previous Catalog before publishing', () => {
    const rootKeys = generateKeyPairSync('ed25519');
    const catalogKeys = generateKeyPairSync('ed25519');
    const signedRoot = structuredClone(root);
    signedRoot.catalogKeys[0].publicKey = rawPublicKey(catalogKeys.publicKey);
    const rootSignature = signTrustMetadata(signedRoot, rootKeys.privateKey);
    const catalogSignature = signTrustMetadata(previousCatalog, catalogKeys.privateKey);

    const verified = verifyCatalogState({
      root: signedRoot,
      rootSignature,
      rootPublicKey: rawPublicKey(rootKeys.publicKey),
      catalog: previousCatalog,
      catalogSignature,
      at: generatedAt
    });
    assert.equal(verified.catalog.sequence, 7);

    assert.throws(
      () => verifyCatalogState({
        root: signedRoot,
        rootSignature: catalogSignature,
        rootPublicKey: rawPublicKey(rootKeys.publicKey),
        catalog: previousCatalog,
        catalogSignature,
        at: generatedAt
      }),
      /Root signature is invalid/
    );

    const revokedRoot = structuredClone(signedRoot);
    revokedRoot.catalogKeys[0].status = 'revoked';
    const revokedRootSignature = signTrustMetadata(revokedRoot, rootKeys.privateKey);
    assert.throws(
      () => verifyCatalogState({
        root: revokedRoot,
        rootSignature: revokedRootSignature,
        rootPublicKey: rawPublicKey(rootKeys.publicKey),
        catalog: previousCatalog,
        catalogSignature,
        at: generatedAt
      }),
      /trusted Catalog verification key/
    );
  });

  it('prepares a signed renewal from the verified previous Catalog', () => {
    const rootKeys = generateKeyPairSync('ed25519');
    const catalogKeys = generateKeyPairSync('ed25519');
    const signedRoot = structuredClone(root);
    signedRoot.catalogKeys[0].publicKey = rawPublicKey(catalogKeys.publicKey);
    const renewed = prepareCatalogRenewal({
      root: signedRoot,
      rootSignature: signTrustMetadata(signedRoot, rootKeys.privateKey),
      rootPublicKey: rawPublicKey(rootKeys.publicKey),
      previousCatalog,
      previousCatalogSignature: signTrustMetadata(previousCatalog, catalogKeys.privateKey),
      catalogKeyId,
      catalogPrivateKey: catalogKeys.privateKey,
      generatedAt,
      expiresAt
    });

    assert.equal(renewed.catalog.sequence, 8);
    assert.deepEqual(renewed.catalog.apps, previousCatalog.apps);
    assert.equal(
      verifyTrustMetadataSignature(renewed.catalog, renewed.signature, catalogKeys.publicKey),
      true
    );
  });

  it('prepares a verifiable Catalog from five inspected Codec packages', async () => {
    const directory = await mkdtemp(path.join(tmpdir(), 'attool-catalog-release-'));
    const rootKeys = generateKeyPairSync('ed25519');
    const catalogKeys = generateKeyPairSync('ed25519');
    const publisherKeys = generateKeyPairSync('ed25519');
    const signedRoot = structuredClone(root);
    signedRoot.catalogKeys[0].publicKey = rawPublicKey(catalogKeys.publicKey);
    signedRoot.publishers[0].keys[0].publicKey = rawPublicKey(publisherKeys.publicKey);
    try {
      const assets = [];
      for (const [os, arch] of [
        ['linux', 'aarch64'],
        ['linux', 'x86_64'],
        ['macos', 'aarch64'],
        ['macos', 'x86_64'],
        ['windows', 'x86_64']
      ]) {
        const packagePath = await createPluginPackage(
          directory,
          publisherKeys.privateKey,
          os,
          arch
        );
        const fileName = path.basename(packagePath);
        assets.push({
          fileName,
          size: (await readFile(packagePath)).byteLength,
          url: `https://github.com/attsontools/atcodec/releases/download/${tagName}/${fileName}`
        });
      }

      const prepared = await prepareCatalogRelease({
        root: signedRoot,
        rootSignature: signTrustMetadata(signedRoot, rootKeys.privateKey),
        rootPublicKey: rawPublicKey(rootKeys.publicKey),
        previousCatalog,
        previousCatalogSignature: signTrustMetadata(previousCatalog, catalogKeys.privateKey),
        application: codecApplication,
        release: { tagName, publishedAt: generatedAt, notes: 'Production drill', assets },
        assetDirectory: directory,
        catalogKeyId,
        catalogPrivateKey: catalogKeys.privateKey,
        publisherKeyId,
        generatedAt,
        expiresAt
      });

      assert.equal(prepared.catalog.sequence, 8);
      assert.equal(
        verifyTrustMetadataSignature(prepared.catalog, prepared.signature, catalogKeys.publicKey),
        true
      );

      const initial = await prepareCatalogRelease({
        root: signedRoot,
        rootSignature: signTrustMetadata(signedRoot, rootKeys.privateKey),
        rootPublicKey: rawPublicKey(rootKeys.publicKey),
        application: codecApplication,
        release: { tagName, publishedAt: generatedAt, notes: 'Initial production release', assets },
        assetDirectory: directory,
        catalogKeyId,
        catalogPrivateKey: catalogKeys.privateKey,
        publisherKeyId,
        generatedAt,
        expiresAt
      });
      assert.equal(initial.catalog.sequence, 1);
      assert.equal(initial.catalog.apps[0].name, '编码转换');
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });

  it('accepts the pnpm argument separator in the Catalog publisher CLI', () => {
    const missingRoot = path.join(tmpdir(), 'attool-missing-catalog-root.json');
    const result = spawnSync('pnpm', [
      'publish:catalog',
      '--',
      '--app', 'com.attson.codec',
      '--root', missingRoot,
      '--root-signature', 'missing-root-signature',
      '--release', 'missing-release',
      '--assets', 'missing-assets',
      '--output', 'missing-output',
      '--generated-at', generatedAt,
      '--expires-at', expiresAt
    ], {
      cwd: path.resolve(import.meta.dirname, '../..'),
      encoding: 'utf8'
    });
    const output = `${result.stdout}\n${result.stderr}`;

    assert.equal(result.status, 1);
    assert.doesNotMatch(output, /Invalid argument/);
    assert.match(output, /ENOENT/);
    assert.match(output, /attool-missing-catalog-root\.json/);
  });

  it('rejects applications that are not in the release registry', () => {
    const result = spawnSync('pnpm', [
      'publish:catalog',
      '--',
      '--app', 'com.example.untrusted',
      '--root', 'missing-root',
      '--root-signature', 'missing-root-signature',
      '--release', 'missing-release',
      '--assets', 'missing-assets',
      '--output', 'missing-output',
      '--generated-at', generatedAt,
      '--expires-at', expiresAt
    ], {
      cwd: path.resolve(import.meta.dirname, '../..'),
      encoding: 'utf8'
    });

    assert.equal(result.status, 1);
    assert.match(`${result.stdout}\n${result.stderr}`, /Unknown Catalog application: com\.example\.untrusted/);
  });

  it('dispatches Catalog releases by registered application ID', async () => {
    const workflow = await readFile(
      path.resolve(import.meta.dirname, '../workflows/catalog.yml'),
      'utf8'
    );

    assert.match(workflow, /^\s+app_id:\s*$/m);
    assert.match(workflow, /^\s+release_tag:\s*$/m);
    assert.match(workflow, /\.github\/catalog\/apps\.json/);
    assert.match(workflow, /--app "\$APP_ID"/);
    assert.match(workflow, /https:\/\/gh-proxy\.com\/\$DOWNLOAD_URL/);
    assert.doesNotMatch(workflow, /gh release download/);
    assert.doesNotMatch(workflow, /^\s+codec_tag:\s*$/m);
  });

  it('does not require Codec release inputs in renewal mode', () => {
    const missingRoot = path.join(tmpdir(), 'attool-missing-renewal-root.json');
    const result = spawnSync('pnpm', [
      'publish:catalog',
      '--',
      '--mode', 'renew',
      '--root', missingRoot,
      '--root-signature', 'missing-root-signature',
      '--catalog', 'missing-catalog',
      '--catalog-signature', 'missing-catalog-signature',
      '--output', 'missing-output',
      '--generated-at', generatedAt,
      '--expires-at', expiresAt
    ], {
      cwd: path.resolve(import.meta.dirname, '../..'),
      encoding: 'utf8'
    });
    const output = `${result.stdout}\n${result.stderr}`;

    assert.equal(result.status, 1);
    assert.doesNotMatch(output, /--release is required|--assets is required/);
    assert.match(output, /ENOENT/);
    assert.match(output, /attool-missing-renewal-root\.json/);
  });
});

function trustKey(keyId) {
  return {
    keyId,
    algorithm: 'ed25519',
    publicKey: 'ERERERERERERERERERERERERERERERERERERERERERE=',
    status: 'active',
    notBefore: '2026-11-01T00:00:00Z',
    notAfter: '2027-05-01T00:00:00Z'
  };
}

function release() {
  return {
    tagName,
    publishedAt: '2026-11-11T00:00:00Z',
    notes: 'Production drill',
    assets: [
      artifact('linux', 'aarch64'),
      artifact('linux', 'x86_64'),
      artifact('macos', 'aarch64'),
      artifact('macos', 'x86_64'),
      artifact('windows', 'x86_64')
    ]
  };
}

function artifact(os, arch) {
  const fileName = `AT.Codec_${version}_${os}_${arch}.atpkg`;
  return {
    os,
    arch,
    fileName,
    size: 4096,
    sha256: 'a'.repeat(64),
    url: `https://github.com/attsontools/atcodec/releases/download/${tagName}/${fileName}`
  };
}

function textRelease() {
  return {
    tagName,
    publishedAt: '2026-11-11T00:00:00Z',
    notes: 'Text production drill',
    assets: [
      textArtifact('linux', 'aarch64'),
      textArtifact('linux', 'x86_64'),
      textArtifact('macos', 'aarch64'),
      textArtifact('macos', 'x86_64'),
      textArtifact('windows', 'x86_64')
    ]
  };
}

function textArtifact(os, arch) {
  const fileName = `AT.Text_${version}_${os}_${arch}.atpkg`;
  return {
    os,
    arch,
    fileName,
    size: 4096,
    sha256: 'b'.repeat(64),
    url: `https://github.com/attsontools/attext/releases/download/${tagName}/${fileName}`
  };
}

function networkRelease() {
  return {
    tagName,
    publishedAt: '2026-11-11T00:00:00Z',
    notes: 'Network production drill',
    assets: [
      networkArtifact('linux', 'aarch64'),
      networkArtifact('linux', 'x86_64'),
      networkArtifact('macos', 'aarch64'),
      networkArtifact('macos', 'x86_64'),
      networkArtifact('windows', 'x86_64')
    ]
  };
}

function networkArtifact(os, arch) {
  const fileName = `AT.Network_${version}_${os}_${arch}.atpkg`;
  return {
    os,
    arch,
    fileName,
    size: 4096,
    sha256: 'c'.repeat(64),
    url: `https://github.com/attsontools/atnetwork/releases/download/${tagName}/${fileName}`
  };
}

function aiRelease() {
  return {
    tagName,
    publishedAt: '2026-11-11T00:00:00Z',
    notes: 'AI production drill',
    assets: [
      aiArtifact('linux', 'aarch64'),
      aiArtifact('linux', 'x86_64'),
      aiArtifact('macos', 'aarch64'),
      aiArtifact('macos', 'x86_64'),
      aiArtifact('windows', 'x86_64')
    ]
  };
}

function aiArtifact(os, arch) {
  const fileName = `AT.AI_${version}_${os}_${arch}.atpkg`;
  return {
    os,
    arch,
    fileName,
    size: 4096,
    sha256: 'd'.repeat(64),
    url: `https://github.com/attsontools/atai/releases/download/${tagName}/${fileName}`
  };
}

function rawPublicKey(publicKey) {
  const jwk = publicKey.export({ format: 'jwk' });
  return Buffer.from(jwk.x, 'base64url').toString('base64');
}

async function createPluginPackage(
  directory,
  privateKey,
  os = 'linux',
  arch = 'x86_64',
  {
    application = codecApplication,
    publisherKeyId: manifestPublisherKeyId = publisherKeyId,
    omitFile,
    extraFile,
    serviceEntryOverride
  } = {}
) {
  const stage = path.join(directory, 'stage');
  await rm(stage, { recursive: true, force: true });
  const ui = path.join(stage, 'ui');
  await mkdir(ui, { recursive: true });
  const content = Buffer.from(`<main>${application.name}</main>`);
  await writeFile(path.join(ui, 'index.html'), content);
  const files = { 'ui/index.html': createHash('sha256').update(content).digest('hex') };
  let nativeService;
  if (application.hostApi.max === '2.x') {
    const native = path.join(stage, 'native');
    const service = Buffer.from(`service-${os}-${arch}-${version}`);
    const serviceName = application.appId === 'com.attson.aria2'
      ? `ataria2-service${os === 'windows' ? '.exe' : ''}`
      : application.appId === 'com.attson.clipboard'
        ? `atclipboard-service${os === 'windows' ? '.exe' : ''}`
        : application.appId === 'com.attson.template'
          ? `attemplate-service${os === 'windows' ? '.exe' : ''}`
          : application.appId === 'com.attson.video'
            ? `atvideo-service${os === 'windows' ? '.exe' : ''}`
            : application.appId === 'com.attson.network'
              ? `atnetwork-service${os === 'windows' ? '.exe' : ''}`
              : application.appId === 'com.attson.ai'
                ? `atai-service${os === 'windows' ? '.exe' : ''}`
                : 'athttp-service';
    await mkdir(native, { recursive: true });
    await writeFile(path.join(native, serviceName), service);
    files[`native/${serviceName}`] = createHash('sha256').update(service).digest('hex');
    const serviceEntry = serviceEntryOverride || `native/${serviceName}`;
    if (serviceEntryOverride && serviceEntryOverride !== `native/${serviceName}`) {
      await writeFile(path.join(stage, serviceEntryOverride), service);
      files[serviceEntryOverride] = createHash('sha256').update(service).digest('hex');
    }
    nativeService = {
      entry: serviceEntry,
      version,
      sha256: files[serviceEntry],
      protocolVersion: 1,
      ...(['com.attson.clipboard', 'com.attson.ai'].includes(application.appId)
        ? { lifecycle: 'background' }
        : {})
    };
  }
  if (application.appId === 'com.attson.aria2') {
    const payloads = {
      LICENSE: Buffer.from('AT Aria2 license fixture'),
      'licenses/aria2-COPYING': Buffer.from('aria2 GPL fixture'),
      'licenses/aria2-LICENSE.OpenSSL': Buffer.from('OpenSSL notice fixture'),
      [`native/aria2c${os === 'windows' ? '.exe' : ''}`]: Buffer.from(`aria2-${os}-${arch}`),
      'ui/assets/app.js': Buffer.from('console.log("aria2 fixture")')
    };
    for (const [relative, bytes] of Object.entries(payloads)) {
      if (relative === omitFile) continue;
      await mkdir(path.dirname(path.join(stage, relative)), { recursive: true });
      await writeFile(path.join(stage, relative), bytes);
      files[relative] = createHash('sha256').update(bytes).digest('hex');
    }
  }
  if (application.appId === 'com.attson.clipboard') {
    const payloads = {
      LICENSE: Buffer.from('AT Clipboard license fixture'),
      'ui/history.html': Buffer.from('<main>Clipboard history</main>'),
      'ui/preview.html': Buffer.from('<main>Clipboard preview</main>'),
      'ui/assets/app.js': Buffer.from('console.log("clipboard fixture")')
    };
    for (const [relative, bytes] of Object.entries(payloads)) {
      if (relative === omitFile) continue;
      await mkdir(path.dirname(path.join(stage, relative)), { recursive: true });
      await writeFile(path.join(stage, relative), bytes);
      files[relative] = createHash('sha256').update(bytes).digest('hex');
    }
  }
  if (application.appId === 'com.attson.template') {
    const payloads = {
      LICENSE: Buffer.from('AT Template license fixture'),
      'THIRD_PARTY_NOTICES.md': Buffer.from('Template third-party notices fixture'),
      'licenses/Pillow-HPND.txt': Buffer.from('Pillow license fixture'),
      'licenses/PyInstaller-GPL-2.0-or-later-with-bootloader-exception.txt': Buffer.from('PyInstaller license fixture'),
      'licenses/psd-tools-MIT.txt': Buffer.from('psd-tools license fixture'),
      [`native/psd-bridge${os === 'windows' ? '.exe' : ''}`]: Buffer.from(`psd-${os}-${arch}`),
      'ui/assets/app.js': Buffer.from('console.log("template fixture")')
    };
    for (const [relative, bytes] of Object.entries(payloads)) {
      if (relative === omitFile) continue;
      await mkdir(path.dirname(path.join(stage, relative)), { recursive: true });
      await writeFile(path.join(stage, relative), bytes);
      files[relative] = createHash('sha256').update(bytes).digest('hex');
    }
  }
  if (application.appId === 'com.attson.video') {
    const extension = os === 'windows' ? '.exe' : '';
    const payloads = {
      LICENSE: Buffer.from('AT Video license fixture'),
      'THIRD_PARTY_NOTICES.md': Buffer.from('Video third-party notices fixture'),
      'licenses/QuickJS-ng-MIT.txt': Buffer.from('QuickJS license fixture'),
      'licenses/yt-dlp-UNLICENSE.txt': Buffer.from('yt-dlp notice fixture'),
      'licenses/yt-dlp-ejs-LICENSE.txt': Buffer.from('yt-dlp-ejs license fixture'),
      [`native/youtube-bridge${extension}`]: Buffer.from(`youtube-bridge-${os}-${arch}`),
      [`native/qjs${extension}`]: Buffer.from(`quickjs-${os}-${arch}`),
      'runtime-manifest.json': Buffer.from('{"runtime":"video fixture"}'),
      'ui/assets/app.js': Buffer.from('console.log("video fixture")')
    };
    for (const [relative, bytes] of Object.entries(payloads)) {
      if (relative === omitFile) continue;
      await mkdir(path.dirname(path.join(stage, relative)), { recursive: true });
      await writeFile(path.join(stage, relative), bytes);
      files[relative] = createHash('sha256').update(bytes).digest('hex');
    }
  }
  if (application.appId === 'com.attson.network') {
    const payloads = {
      LICENSE: Buffer.from('AT Network license fixture'),
      'THIRD_PARTY_NOTICES.md': Buffer.from('Network third-party notices fixture'),
      'ui/assets/app.js': Buffer.from('console.log("network fixture")')
    };
    for (const [relative, bytes] of Object.entries(payloads)) {
      if (relative === omitFile) continue;
      await mkdir(path.dirname(path.join(stage, relative)), { recursive: true });
      await writeFile(path.join(stage, relative), bytes);
      files[relative] = createHash('sha256').update(bytes).digest('hex');
    }
  }
  if (application.appId === 'com.attson.ai') {
    const payloads = {
      LICENSE: Buffer.from('AT AI license fixture'),
      'THIRD_PARTY_NOTICES.md': Buffer.from('AT AI third-party notices fixture'),
      'ui/assets/app.js': Buffer.from('console.log("ai fixture")')
    };
    for (const [relative, bytes] of Object.entries(payloads)) {
      if (relative === omitFile) continue;
      await mkdir(path.dirname(path.join(stage, relative)), { recursive: true });
      await writeFile(path.join(stage, relative), bytes);
      files[relative] = createHash('sha256').update(bytes).digest('hex');
    }
  }
  if (extraFile) {
    const bytes = Buffer.from('unexpected fixture');
    await mkdir(path.dirname(path.join(stage, extraFile)), { recursive: true });
    await writeFile(path.join(stage, extraFile), bytes);
    files[extraFile] = createHash('sha256').update(bytes).digest('hex');
  }
  const manifest = parseManifest({
    schemaVersion: 1,
    appId: application.appId,
    name: application.name,
    version,
    publisher: { id: application.publisherId, name: 'Attson', keyId: manifestPublisherKeyId },
    target: { os, arch },
    hostApi: application.hostApi,
    ui: application.appId === 'com.attson.clipboard'
      ? {
          entry: 'ui/index.html',
          windows: {
            history: { entry: 'ui/history.html', presentation: 'bottomPanel' },
            preview: { entry: 'ui/preview.html', presentation: 'centeredDialog' }
          }
        }
      : { entry: 'ui/index.html' },
    permissions: application.permissions,
    ...(nativeService ? { nativeService } : {}),
    files
  });
  await writeFile(path.join(stage, 'manifest.json'), `${JSON.stringify(manifest, null, 2)}\n`);
  await writeFile(path.join(stage, 'manifest.sig'), `${signManifest(manifest, privateKey)}\n`);
  const packagePath = path.join(
    directory,
    `${application.artifactPrefix}_${version}_${os}_${arch}.atpkg`
  );
  await rm(packagePath, { force: true });
  zipPackage(stage, packagePath);
  return packagePath;
}

function zipPackage(stage, output) {
  const entries = collectPackageEntries(stage);
  const zipped = spawnSync('zip', ['-X', '-D', '-q', output, ...entries], {
    cwd: stage,
    encoding: 'utf8'
  });
  if (zipped.status !== 0) throw new Error(zipped.stderr || 'zip failed');
}

function collectPackageEntries(directory, prefix = '') {
  const entries = [];
  for (const name of readdirSync(path.join(directory, prefix), { withFileTypes: true })) {
    const relative = path.posix.join(prefix, name.name);
    if (name.isDirectory()) entries.push(...collectPackageEntries(directory, relative));
    else entries.push(relative);
  }
  return entries.sort();
}

function zipPackageWithDuplicate(stage, output) {
  const script = [
    'import os, sys, zipfile',
    'stage, output = sys.argv[1:3]',
    "names = ['manifest.json', 'manifest.sig', 'ui/index.html', 'ui/index.html']",
    "with zipfile.ZipFile(output, 'w') as archive:",
    '    for name in names:',
    '        archive.write(os.path.join(stage, name), name)'
  ].join('\n');
  const zipped = spawnSync('python3', ['-c', script, stage, output], { encoding: 'utf8' });
  if (zipped.status !== 0) throw new Error(zipped.stderr || 'duplicate zip fixture failed');
}
