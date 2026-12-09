import { imagePermission, validImageParams, validImageMainActivation, validImageSelection, publicImageResult, publicImageEvent, imageErrorCode } from './imageContract';
import type { InstalledPlugin } from './types';
import {
  AppActivationError,
  type AcceptedAppActivation,
  type AppActivationNotification,
  type AppActivationRequest
} from './appActivation';

type ApiVersion = '1.0' | '2.0';
const LEGACY_MAX_MESSAGE_BYTES = 1024 * 1024;
const HTTP_MAX_MESSAGE_BYTES = 8 * 1024 * 1024;
const AUXILIARY_PAYLOAD_MAX_BYTES = 64 * 1024;
const CLIPBOARD_PREVIEW_MAX_BYTES = 2 * 1024 * 1024;
const CLIPBOARD_LIST_MAX_ITEMS = 100;
const DOWNLOAD_TASK_METHODS = new Set([
  'download.defaultDirectory',
  'download.settings.get',
  'download.settings.update',
  'download.tasks.list',
  'download.tasks.start',
  'download.tasks.cancel',
  'download.tasks.openFolder',
  'download.tasks.clearCompleted',
  'download.tasks.delete'
]);
const TEMPLATE_PROJECT_METHODS = new Set([
  'template.templates.list',
  'template.templates.load',
  'template.templates.save',
  'template.templates.rename',
  'template.templates.delete',
  'template.psd.import',
  'template.assets.import',
  'template.assets.save',
  'template.assets.list',
  'template.assets.delete',
  'template.batch.sources.register',
  'template.batch.run',
  'template.batch.save',
  'template.settings.get',
  'template.settings.update'
]);
const CLIPBOARD_HISTORY_METHODS = new Set([
  'clipboard.history.list',
  'clipboard.history.get',
  'clipboard.history.pin',
  'clipboard.history.delete',
  'clipboard.history.clearUnpinned',
  'clipboard.history.restore',
  'clipboard.settings.get',
  'clipboard.settings.update'
]);
const VIDEO_EXTRACT_HOSTS: Record<string, ReadonlySet<string>> = {
  'video.douyin.resolve': new Set(['v.douyin.com']),
  'video.douyin.extract': new Set(['www.douyin.com', 'www.iesdouyin.com']),
  'video.xhs.extract': new Set(['xhslink.com', 'www.xiaohongshu.com']),
  'video.bilibili.extract': new Set(['www.bilibili.com', 'm.bilibili.com', 'b23.tv']),
  'video.youtube.extract': new Set(['www.youtube.com', 'youtube.com', 'm.youtube.com', 'youtu.be'])
};
const NETWORK_DIAGNOSTIC_METHODS = new Set([
  'network.ping',
  'network.ports.check',
  'network.dns.resolve'
]);
const AI_CHAT_METHODS = new Set([
  'ai.providers.list',
  'ai.providers.upsert',
  'ai.providers.delete',
  'ai.providers.models.fetch',
  'ai.models.list',
  'ai.models.upsert',
  'ai.models.delete',
  'ai.sessions.list',
  'ai.sessions.create',
  'ai.sessions.get',
  'ai.sessions.update',
  'ai.sessions.delete',
  'ai.messages.send',
  'ai.messages.cancel',
  'ai.messages.retry',
  'ai.sessions.export',
  'ai.config.export',
  'ai.config.import',
  'ai.attachments.import'
]);
const AI_MAX_PARAMS_BYTES = 2 * 1024 * 1024;
const AI_MAX_DELTA_BYTES = 64 * 1024;
const AI_MAX_ERROR_BYTES = 2 * 1024;

type RpcBase = {
  jsonrpc: '2.0';
  apiVersion: ApiVersion;
  appId: string;
};

type RpcRequest = RpcBase & {
  id: string;
  method: string;
  params: unknown;
};

type RpcNotification = RpcBase & {
  method: string;
  params: unknown;
};

type RpcSuccess = RpcBase & {
  id: string;
  result: unknown;
};

type RpcFailure = RpcBase & {
  id: string;
  error: {
    code: number;
    message: string;
    data: { code: string };
  };
};

export type HostRpcMessage = RpcRequest | RpcNotification | RpcSuccess | RpcFailure;

export interface HostMessagePort {
  onmessage: ((event: MessageEvent<HostRpcMessage>) => void) | null;
  postMessage(message: HostRpcMessage): void;
  start(): void;
  close(): void;
}

export interface HostFileSaveRequest {
  suggestedName: string;
  content: string;
  encoding: 'utf8' | 'base64';
}

export interface HostTemplateFilePickRequest {
  kind: 'psd' | 'image';
  multiple: boolean;
}

export interface HostSelectedPath {
  path: string;
  name: string;
}

export interface HostUiSize { width: number; height: number }
export interface HostUiInputRegion extends HostUiSize { x: number; y: number }
export interface HostAiAttachment extends HostSelectedPath {
  mime: 'image/png' | 'image/jpeg' | 'image/webp';
}

export interface HostUiOpenRequest {
  windowId: string;
  payload: unknown;
}

export interface PluginHostSession {
  readonly sessionId: string;
  readonly correlationId: string;
  notifyTheme(theme: 'dark' | 'light'): void;
  notifyNativeServiceEvent(event: unknown): void;
  notifyActivated(payload: unknown): void;
  notifyAppActivated(activation: AppActivationNotification): void;
  terminate(): void;
}

type SessionOptions = {
  app: InstalledPlugin;
  port: HostMessagePort;
  windowId?: string;
  sessionId?: string;
  correlationId?: string;
  theme(): 'dark' | 'light';
  notify(input: { title?: string; message: string; kind: 'info' | 'success' | 'warning' | 'error' }): Promise<void>;
  saveFile(input: HostFileSaveRequest): Promise<{ cancelled: boolean; path?: string }>;
  pickFile?(): Promise<{ path: string; name: string } | null>;
  pickDirectory?(defaultPath?: string): Promise<string | null>;
  pickTemplateFiles?(input: HostTemplateFilePickRequest): Promise<HostSelectedPath[] | null>;
  pickTemplateDirectory?(): Promise<HostSelectedPath | null>;
  pickAiAttachment?(): Promise<HostAiAttachment | null>;
  copyText?(text: string): Promise<void>;
  openExternal?(url: string): Promise<void>;
  openVideoDownloadedFile?(path: string): Promise<void>;
  revealVideoDownloadedFile?(path: string): Promise<void>;
  createVideoPreviewStream?(input: { url: string; platform?: string }): Promise<unknown>;
  releaseVideoPreviewStream?(streamId: string): Promise<void>;
  openVideoWebviewSession?(input: {
    partition: 'douyin';
    url: string;
    title?: string;
    expectedCookies?: string[];
  }): Promise<unknown>;
  extractVideoWebviewMedia?(input: {
    partition: 'douyin';
    url: string;
    profile: 'douyin-video';
    timeoutMs?: number;
  }): Promise<unknown>;
  clearVideoWebviewSession?(partition: 'douyin'): Promise<void>;
  requestNativeService?(method: string, params: unknown): Promise<unknown>;
  pickImageSelection?(kind: 'files' | 'directory' | 'save', params: unknown): Promise<unknown>;
  frameOrigin?: string;
  shortcutState?(): Promise<unknown>;
  resolveResource?(resourceId: string): Promise<unknown>;
  releaseResource?(resourceId: string): Promise<unknown>;
  activateApp?(request: AppActivationRequest): AcceptedAppActivation | Promise<AcceptedAppActivation>;
  openAuxiliaryWindow?(input: HostUiOpenRequest): Promise<unknown>;
  closeAuxiliaryWindow?(options?: { retain?: boolean }): Promise<void>;
  resizeAuxiliaryWindow?(size: HostUiSize): Promise<unknown>;
  startAuxiliaryDrag?(): Promise<void>;
  setAuxiliaryInputRegion?(region: HostUiInputRegion | null): Promise<void>;
  onHandshake?(): void;
  maxMessageBytes?: number;
};

class RpcDispatchError extends Error {
  constructor(
    readonly stableCode: string,
    message: string,
    readonly rpcCode = -32000
  ) {
    super(message);
  }
}

export function createPluginHostSession(options: SessionOptions): PluginHostSession {
  const apiVersion: ApiVersion = options.app.nativeService ? '2.0' : '1.0';
  const maxMessageBytes = options.app.appId === 'com.attson.image'
    ? Math.min(options.maxMessageBytes ?? 2 * 1024 * 1024, 2 * 1024 * 1024)
    : options.maxMessageBytes ?? (apiVersion === '2.0' ? HTTP_MAX_MESSAGE_BYTES : LEGACY_MAX_MESSAGE_BYTES);
  const sessionId = options.sessionId ?? crypto.randomUUID();
  const correlationId = options.correlationId ?? crypto.randomUUID();
  const cancelled = new Set<string>();
  const pendingImageRequests = new Set<string>();
  const releasedImageResources = new Set<string>();
  const selectedFiles = new Map<string, string>();
  const templateSelections = new Map<
    string,
    HostSelectedPath & { kind: HostTemplateFilePickRequest['kind'] | 'directory' }
  >();
  const consumedTemplateTokens = new Set<string>();
  const aiAttachments = new Map<string, HostAiAttachment>();
  const consumedAiAttachmentTokens = new Set<string>();
  let handshaken = false;
  let terminated = false;
  let pinActivationRevision = 0;

  function post(message: HostRpcMessage) {
    if (terminated) return;
    const bytes = messageBytes(message);
    if (bytes > maxMessageBytes) return;
    options.port.postMessage(message);
  }

  function success(id: string, result: unknown) {
    if (options.app.appId === 'com.attson.image' && hasReleasedImageResource(result)) {
      failure(id, new RpcDispatchError('HOST_RESOURCE_INVALID', 'Frame resource is unavailable or invalid'));
      return;
    }
    const message: RpcSuccess = {
      jsonrpc: '2.0',
      id,
      apiVersion,
      appId: options.app.appId,
      result
    };
    if (messageBytes(message) > maxMessageBytes) {
      failure(id, new RpcDispatchError('HOST_MESSAGE_TOO_LARGE', 'Host response is too large'));
      return;
    }
    post(message);
  }

  function failure(id: string, error: RpcDispatchError) {
    post({
      jsonrpc: '2.0',
      id,
      apiVersion,
      appId: options.app.appId,
      error: {
        code: error.rpcCode,
        message: error.message,
        data: { code: error.stableCode }
      }
    });
  }

  function requirePermission(permission: string) {
    if (!options.app.permissions.includes(permission)) {
      throw new RpcDispatchError(
        'HOST_PERMISSION_DENIED',
        `Permission is not granted: ${permission}`,
        -32003
      );
    }
  }

  async function dispatch(
    request: RpcRequest,
    onAcceptedActivation?: (activation: AcceptedAppActivation) => void
  ): Promise<unknown> {
    if (request.method === 'host.handshake') {
      handshaken = true;
      return {
        apiVersion,
        sessionId,
        correlationId,
        capabilities: [...options.app.permissions],
        metadata: {
          appId: options.app.appId,
          name: options.app.name,
          version: options.app.version
        },
        theme: options.theme()
      };
    }
    if (!handshaken) {
      throw new RpcDispatchError(
        'HOST_HANDSHAKE_REQUIRED',
        'Host handshake is required',
        -32001
      );
    }
    switch (request.method) {
      case 'host.theme.get':
        requirePermission('host.theme.read');
        return { theme: options.theme() };
      case 'host.app.getMetadata':
        return {
          appId: options.app.appId,
          name: options.app.name,
          version: options.app.version,
          publisherId: options.app.publisherId
        };
      case 'host.notification.show': {
        requirePermission('host.notification.show');
        const params = asRecord(request.params);
        const message = requiredString(params.message, 'message', 2000);
        const title = optionalString(params.title, 'title', 200);
        const kind = params.kind ?? 'info';
        if (!['info', 'success', 'warning', 'error'].includes(String(kind))) {
          throw invalidParams('kind');
        }
        await options.notify({
          title,
          message,
          kind: kind as 'info' | 'success' | 'warning' | 'error'
        });
        return { shown: true };
      }
      case 'host.file.save': {
        requirePermission('host.file.save');
        const params = asRecord(request.params);
        const suggestedName = requiredString(params.suggestedName, 'suggestedName', 255);
        if (suggestedName.includes('/') || suggestedName.includes('\\')) {
          throw invalidParams('suggestedName');
        }
        const content = requiredString(params.content, 'content', maxMessageBytes);
        const encoding = params.encoding ?? 'utf8';
        if (encoding !== 'utf8' && encoding !== 'base64') throw invalidParams('encoding');
        return options.saveFile({ suggestedName, content, encoding });
      }
      case 'host.http.pickFile': {
        requirePermission('host.http.request');
        if (!options.pickFile) {
          throw new RpcDispatchError('HOST_FILE_PICK_UNAVAILABLE', 'File selection is unavailable');
        }
        const selected = await options.pickFile();
        if (!selected) return { cancelled: true };
        const token = `host-file:${crypto.randomUUID()}`;
        selectedFiles.set(token, selected.path);
        return { cancelled: false, token, name: selected.name };
      }
      case 'host.http.copyText': {
        requirePermission('host.http.request');
        if (!options.copyText) {
          throw new RpcDispatchError('HOST_CLIPBOARD_WRITE_UNAVAILABLE', 'Clipboard write is unavailable');
        }
        const params = asRecord(request.params);
        const text = requiredString(params.text, 'text', maxMessageBytes);
        await options.copyText(text);
        return { copied: true };
      }
      case 'host.clipboard.writeText': {
        requirePermission('host.clipboard.write');
        if (!options.copyText) {
          throw new RpcDispatchError('HOST_CLIPBOARD_WRITE_UNAVAILABLE', 'Clipboard write is unavailable');
        }
        const params = asRecord(request.params);
        const text = requiredString(params.text, 'text', 1024 * 1024);
        if (new TextEncoder().encode(text).byteLength > 1024 * 1024) throw invalidParams('text');
        await options.copyText(text);
        return { copied: true };
      }
      case 'host.external.open': {
        requirePermission('host.external.open');
        if (!options.openExternal) {
          throw new RpcDispatchError('HOST_EXTERNAL_OPEN_UNAVAILABLE', 'External URL opening is unavailable');
        }
        const params = asRecord(request.params);
        const url = requiredString(params.url, 'url', 4096);
        let parsed: URL;
        try {
          parsed = new URL(url);
        } catch {
          throw invalidParams('url');
        }
        if (
          (parsed.protocol !== 'http:' && parsed.protocol !== 'https:')
          || parsed.username.length > 0
          || parsed.password.length > 0
        ) {
          throw invalidParams('url');
        }
        await options.openExternal(url);
        return { opened: true };
      }
      case 'host.download.pickDirectory': {
        requirePermission('host.download.tasks');
        if (!options.pickDirectory) {
          throw new RpcDispatchError(
            'HOST_DIRECTORY_PICK_UNAVAILABLE',
            'Directory selection is unavailable'
          );
        }
        const params = asRecord(request.params);
        const defaultPath = optionalString(params.defaultPath, 'defaultPath', 4096);
        const path = await options.pickDirectory(defaultPath);
        return path ? { cancelled: false, path } : { cancelled: true };
      }
      case 'host.http.request':
        return dispatchHttpRequest(request, 'host.http.request', (method) =>
          method === 'http.send' || method === 'http.cancel'
        );
      case 'host.http.stream':
        return dispatchHttpRequest(request, 'host.http.stream', (method) =>
          method === 'stream.open'
          || method === 'stream.close'
          || method === 'stream.send'
          || method === 'stream.snapshot'
        );
      case 'host.http.data':
        return dispatchHttpRequest(request, 'host.http.data', (method) => method.startsWith('data.'));
      case 'host.download.tasks':
        return dispatchDownloadRequest(request);
      case 'host.app.activate': {
        requirePermission('host.app.activate');
        if (!options.activateApp) {
          throw new RpcDispatchError('HOST_APP_ACTIVATION_UNAVAILABLE', 'Application activation is unavailable');
        }
        const params = asRecord(request.params);
        const targetAppId = requiredString(params.appId, 'appId', 255);
        const payload = Object.prototype.hasOwnProperty.call(params, 'payload')
          ? params.payload
          : {};
        if (messageBytes(payload) > AUXILIARY_PAYLOAD_MAX_BYTES) {
          throw new RpcDispatchError(
            'HOST_APP_ACTIVATION_PAYLOAD_TOO_LARGE',
            'Application activation payload is too large',
            -32002
          );
        }
        try {
          const accepted = await options.activateApp({
            sourceAppId: options.app.appId,
            targetAppId,
            payload
          });
          onAcceptedActivation?.(accepted);
          return accepted.result;
        } catch (reason) {
          if (reason instanceof AppActivationError) {
            throw new RpcDispatchError(reason.stableCode, reason.message, -32003);
          }
          throw reason;
        }
      }
      case 'host.shortcuts.getState': {
        requirePermission('host.ui.shortcuts');
        requirePermission('host.ui.auxiliary');
        exactRecord(request.params, [], 'params');
        if (!options.app.enabled || options.app.nativeService?.lifecycle !== 'background' || !options.shortcutState) {
          throw new RpcDispatchError('HOST_SHORTCUT_UNAVAILABLE', 'Shortcut registration is unavailable');
        }
        try {
          const state = exactRecord(await options.shortcutState(), ['available', 'unavailableReason', 'registrationError', 'entries'], 'state');
          if (typeof state.available !== 'boolean' || !Array.isArray(state.entries) || state.entries.length > 2
            || (state.unavailableReason !== null && state.unavailableReason !== 'Global shortcuts are unavailable in this Wayland session')
            || (state.registrationError !== null && !['HOST_SHORTCUT_INVALID', 'HOST_SHORTCUT_REGISTRATION_FAILED', 'HOST_SHORTCUT_ROLLBACK_FAILED', 'HOST_SHORTCUT_UNREGISTER_FAILED'].includes(String(state.registrationError)))) {
            throw new Error('invalid shortcut state');
          }
          for (const value of state.entries) {
            const entry = exactRecord(value, ['id', 'windowId', 'systemShortcutCommand'], 'entry');
            if (typeof entry.id !== 'string' || !/^[a-zA-Z0-9_-]{1,128}$/.test(entry.id)
              || typeof entry.windowId !== 'string' || !Object.prototype.hasOwnProperty.call(options.app.windows, entry.windowId)
              || (entry.systemShortcutCommand !== null && entry.systemShortcutCommand !== `attool --plugin-window ${options.app.appId}/${entry.windowId}`)) {
              throw new Error('invalid shortcut target');
            }
          }
          return state;
        } catch {
          throw new RpcDispatchError('HOST_SHORTCUT_UNAVAILABLE', 'Shortcut registration is unavailable');
        }
      }
      case 'host.resources.resolve':
      case 'host.resources.release': {
        if (options.app.appId !== 'com.attson.image' || !options.app.enabled || !options.app.nativeService
          || !options.app.permissions.some((p) => p === 'host.image.process' || p === 'host.image.capture')) {
          throw new RpcDispatchError('HOST_PERMISSION_DENIED', 'Frame resource permission is not granted', -32003);
        }
        const params = exactRecord(request.params, ['resourceId'], 'params');
        const id = requiredString(params.resourceId, 'resourceId', 128);
        if (!/^[a-zA-Z0-9_-]+$/.test(id)) throw invalidParams('resourceId');
        const resolve = request.method === 'host.resources.resolve';
        if (resolve && (terminated || releasedImageResources.has(id))) throw new RpcDispatchError('HOST_RESOURCE_INVALID', 'Frame resource is unavailable or invalid');
        if (!resolve) releasedImageResources.add(id);
        const operation = resolve ? options.resolveResource : options.releaseResource;
        if (!operation) throw new RpcDispatchError('HOST_RESOURCE_INVALID', 'Frame resource is unavailable or invalid');
        try {
          const result = await operation(id);
          if (!resolve) return { released: true };
          if (terminated || releasedImageResources.has(id)) {
            await options.releaseResource?.(id);
            throw new Error('released resource');
          }
          const resource = exactRecord(result, ['resourceId', 'url', 'mime', 'byteLength', 'width', 'height'], 'resource');
          if (resource.resourceId !== id || typeof resource.url !== 'string'
            || !/^http:\/\/127\.0\.0\.1:\d+\/[a-zA-Z0-9/_-]+\/__host_resources\/[a-zA-Z0-9_-]+$/.test(resource.url)
            || !['image/png', 'image/jpeg', 'image/webp', 'video/mp4', 'video/webm'].includes(String(resource.mime))
            || new URL(resource.url).origin !== options.frameOrigin
            || !Number.isSafeInteger(resource.byteLength) || Number(resource.byteLength) <= 0
            || Number(resource.byteLength) > (String(resource.mime).startsWith('video/') ? 4 * 1024 ** 3 : 50 * 1024 ** 2)
            || !validResourceDimensions(resource.width, resource.height)) {
            throw new Error('invalid resource');
          }
          return resource;
        } catch {
          throw new RpcDispatchError('HOST_RESOURCE_INVALID', 'Frame resource is unavailable or invalid');
        }
      }
      case 'host.ui.open': {
        requirePermission('host.ui.auxiliary');
        const params = exactRecord(request.params, ['windowId', 'payload'], 'params');
        const windowId = requiredString(params.windowId, 'windowId', 64);
        if (!Object.prototype.hasOwnProperty.call(options.app.windows, windowId)) {
          throw new RpcDispatchError(
            'HOST_UI_WINDOW_NOT_DECLARED',
            'Auxiliary window is not declared by this application',
            -32003
          );
        }
        const payload = Object.prototype.hasOwnProperty.call(params, 'payload')
          ? params.payload
          : {};
        if (messageBytes(payload) > AUXILIARY_PAYLOAD_MAX_BYTES) {
          throw new RpcDispatchError(
            'HOST_UI_PAYLOAD_TOO_LARGE',
            'Auxiliary window payload is too large',
            -32002
          );
        }
        if (options.app.appId === 'com.attson.image' && !validImageMainActivation(windowId, payload)) throw imageInvalid();
        if (!options.openAuxiliaryWindow) {
          throw new RpcDispatchError('HOST_UI_UNAVAILABLE', 'Auxiliary windows are unavailable');
        }
        return options.openAuxiliaryWindow({ windowId, payload });
      }
      case 'host.ui.resize': {
        requireAuxiliaryPresentation('floatingPin');
        const params = exactRecord(request.params, ['width', 'height'], 'params');
        const size = { width: boundedNumber(params.width, 1, 4096), height: boundedNumber(params.height, 1, 4096) };
        if (!options.resizeAuxiliaryWindow) throw uiUnavailable();
        return options.resizeAuxiliaryWindow(size);
      }
      case 'host.ui.startDrag': {
        requireAuxiliaryPresentation('floatingPin');
        exactRecord(request.params, [], 'params');
        if (!options.startAuxiliaryDrag) throw uiUnavailable();
        await options.startAuxiliaryDrag();
        return { started: true };
      }
      case 'host.ui.setInputRegion': {
        requireAuxiliaryPresentation('fullscreenOverlay');
        const params = exactRecord(request.params, ['region'], 'params');
        let region: HostUiInputRegion | null = null;
        if (params.region !== null) {
          const value = exactRecord(params.region, ['x', 'y', 'width', 'height'], 'region');
          region = {
            x: boundedNumber(value.x, -Number.MAX_SAFE_INTEGER, Number.MAX_SAFE_INTEGER),
            y: boundedNumber(value.y, -Number.MAX_SAFE_INTEGER, Number.MAX_SAFE_INTEGER),
            width: boundedNumber(value.width, 0, Number.MAX_SAFE_INTEGER),
            height: boundedNumber(value.height, 0, Number.MAX_SAFE_INTEGER)
          };
        }
        if (!options.setAuxiliaryInputRegion) throw uiUnavailable();
        await options.setAuxiliaryInputRegion(region);
        return { updated: true };
      }
      case 'host.ui.close': {
        requirePermission('host.ui.auxiliary');
        const params = exactRecord(request.params, ['retain'], 'params');
        if (params.retain !== undefined && typeof params.retain !== 'boolean') {
          throw invalidParams('params.retain');
        }
        if (!options.windowId || !options.closeAuxiliaryWindow) {
          throw new RpcDispatchError(
            'HOST_UI_UNAVAILABLE',
            'The current Host session is not an auxiliary window'
          );
        }
        const retain = params.retain === true;
        const declaration = options.app.windows[options.windowId];
        if (retain && (
          declaration?.presentation !== 'fullscreenOverlay'
          || (declaration.instancePolicy ?? 'single') !== 'single'
        )) throw invalidParams('params.retain');
        await options.closeAuxiliaryWindow(retain ? { retain: true } : undefined);
        return retain ? { closed: false, retained: true } : { closed: true };
      }
      case 'host.image.pickFiles':
      case 'host.image.pickDirectory':
      case 'host.image.pickSavePath': {
        requireImageApp();
        const kind = request.method === 'host.image.pickFiles' ? 'files' : request.method === 'host.image.pickDirectory' ? 'directory' : 'save';
        if (kind !== 'save') requirePermission('host.image.process');
        if (kind === 'files') {
          const params = exactRecord(request.params, ['multiple'], 'params');
          if (typeof params.multiple !== 'boolean') throw imageInvalid();
        } else if (kind === 'save') {
          const params = exactRecord(request.params, ['suggestedName'], 'params');
          const name = requiredString(params.suggestedName, 'suggestedName', 255);
          if (/[\\/]/.test(name) || name === '.' || name === '..') throw imageInvalid();
        } else exactRecord(request.params, [], 'params');
        if (!options.pickImageSelection) throw imageInvalid();
        try {
          const result = await options.pickImageSelection(kind, request.params);
          if (!validImageSelection(kind, result)) throw new Error('IMAGE_SERVICE_RESPONSE_INVALID');
          return result;
        } catch (error) { throw new RpcDispatchError(imageErrorCode(error), 'Image service operation failed'); }
      }
      case 'host.image.process':
      case 'host.image.capture': {
        requireImageApp();
        requirePermission(request.method);
        const params = exactRecord(request.params, ['method', 'params'], 'params');
        const method = typeof params.method === 'string' ? params.method : '';
        if (imagePermission(method) !== request.method) throw new RpcDispatchError('HOST_IMAGE_METHOD_DENIED', 'Image service method is not allowed', -32003);
        if (!validImageParams(method, params.params)) throw imageInvalid();
        if (!options.requestNativeService) throw new RpcDispatchError('IMAGE_SERVICE_NOT_CONNECTED', 'Image service is unavailable');
        try {
          const result = await options.requestNativeService(method, params.params);
          return await publicImageResult(method, result, resolveImageResource);
        } catch (error) { throw new RpcDispatchError(imageErrorCode(error), 'Image service operation failed'); }
      }
      case 'host.clipboard.history':
        return dispatchClipboardRequest(request);
      case 'host.template.pickFiles': {
        requirePermission('host.template.project');
        if (!options.pickTemplateFiles) {
          throw new RpcDispatchError(
            'HOST_TEMPLATE_FILE_PICK_UNAVAILABLE',
            'Template file selection is unavailable'
          );
        }
        const params = asRecord(request.params);
        const kind = params.kind;
        if (kind !== 'psd' && kind !== 'image') throw invalidParams('kind');
        const multiple = requiredBoolean(params.multiple, 'multiple');
        if (kind === 'psd' && multiple) throw invalidParams('multiple');
        const selected = await options.pickTemplateFiles({ kind, multiple });
        if (!selected?.length) return { cancelled: true, files: [] };
        if (
          (kind === 'psd' && selected.length !== 1)
          || selected.some((file) => !templateFileMatchesKind(file.path, kind))
        ) {
          throw new RpcDispatchError(
            'HOST_TEMPLATE_FILE_TYPE_INVALID',
            'Selected template file type is not allowed',
            -32003
          );
        }
        return {
          cancelled: false,
          files: selected.map((file) => {
            const token = `host-template-file:${crypto.randomUUID()}`;
            templateSelections.set(token, { ...file, kind });
            return { token, name: file.name };
          })
        };
      }
      case 'host.template.pickDirectory': {
        requirePermission('host.template.project');
        if (!options.pickTemplateDirectory) {
          throw new RpcDispatchError(
            'HOST_TEMPLATE_DIRECTORY_PICK_UNAVAILABLE',
            'Template directory selection is unavailable'
          );
        }
        asRecord(request.params);
        const selected = await options.pickTemplateDirectory();
        if (!selected) return { cancelled: true };
        const token = `host-template-directory:${crypto.randomUUID()}`;
        templateSelections.set(token, { ...selected, kind: 'directory' });
        return { cancelled: false, token, name: selected.name };
      }
      case 'host.template.project':
        return dispatchTemplateRequest(request);
      case 'host.video.extract':
        return dispatchVideoRequest(request);
      case 'host.video.openDownloadedFile': {
        requirePermission('host.video.extract');
        if (!options.openVideoDownloadedFile) {
          throw new RpcDispatchError('HOST_VIDEO_FILE_OPEN_UNAVAILABLE', 'Video file opener is unavailable');
        }
        const params = exactRecord(request.params, ['path'], 'params');
        const filePath = requiredString(params.path, 'path', 4096);
        try {
          await options.openVideoDownloadedFile(filePath);
          return { opened: true };
        } catch (reason) {
          throw serviceError(reason);
        }
      }
      case 'host.video.revealDownloadedFile': {
        requirePermission('host.video.extract');
        if (!options.revealVideoDownloadedFile) {
          throw new RpcDispatchError('HOST_VIDEO_FILE_REVEAL_UNAVAILABLE', 'Video file reveal is unavailable');
        }
        const params = exactRecord(request.params, ['path'], 'params');
        const filePath = requiredString(params.path, 'path', 4096);
        try {
          await options.revealVideoDownloadedFile(filePath);
          return { revealed: true };
        } catch (reason) {
          throw serviceError(reason);
        }
      }
      case 'host.video.createPreviewStream': {
        requirePermission('host.video.extract');
        if (!options.createVideoPreviewStream || !options.frameOrigin) {
          throw new RpcDispatchError(
            'HOST_VIDEO_PREVIEW_UNAVAILABLE',
            'Video preview stream is unavailable'
          );
        }
        const params = validateVideoPreviewParams(request.params);
        try {
          const raw = asRecord(await options.createVideoPreviewStream(params));
          const streamId = requiredString(raw.streamId, 'streamId', 128);
          const streamUrl = requiredString(raw.streamUrl, 'streamUrl', 4096);
          let parsed: URL;
          try {
            parsed = new URL(streamUrl);
          } catch {
            throw new RpcDispatchError('HOST_VIDEO_PREVIEW_INVALID', 'Preview stream URL is invalid');
          }
          if (parsed.origin !== options.frameOrigin || !parsed.pathname.includes('/__host_streams/')) {
            throw new RpcDispatchError('HOST_VIDEO_PREVIEW_INVALID', 'Preview stream origin is invalid');
          }
          return { streamId, streamUrl };
        } catch (reason) {
          throw serviceError(reason);
        }
      }
      case 'host.video.releasePreviewStream': {
        requirePermission('host.video.extract');
        if (!options.releaseVideoPreviewStream) {
          throw new RpcDispatchError(
            'HOST_VIDEO_PREVIEW_UNAVAILABLE',
            'Video preview stream release is unavailable'
          );
        }
        const params = exactRecord(request.params, ['streamId'], 'params');
        const streamId = requiredString(params.streamId, 'streamId', 128);
        try {
          await options.releaseVideoPreviewStream(streamId);
          return { released: true };
        } catch (reason) {
          throw serviceError(reason);
        }
      }
      case 'host.video.webviewOpenSession': {
        requirePermission('host.video.extract');
        if (!options.openVideoWebviewSession) {
          throw new RpcDispatchError(
            'HOST_VIDEO_WEBVIEW_UNAVAILABLE',
            'Video external webview is unavailable'
          );
        }
        const params = validateVideoWebviewOpenParams(request.params);
        try {
          const raw = asRecord(await options.openVideoWebviewSession(params));
          const status = raw.status;
          if (status !== 'authenticated' && status !== 'updated' && status !== 'cancelled') {
            throw new RpcDispatchError(
              'HOST_VIDEO_WEBVIEW_RESPONSE_INVALID',
              'Video webview session status is invalid'
            );
          }
          return { status };
        } catch (reason) {
          throw serviceError(reason);
        }
      }
      case 'host.video.webviewExtractMedia': {
        requirePermission('host.video.extract');
        if (!options.extractVideoWebviewMedia) {
          throw new RpcDispatchError(
            'HOST_VIDEO_WEBVIEW_UNAVAILABLE',
            'Video external webview is unavailable'
          );
        }
        const params = validateVideoWebviewExtractParams(request.params);
        try {
          return validateVideoWebviewExtractResponse(await options.extractVideoWebviewMedia(params));
        } catch (reason) {
          throw serviceError(reason);
        }
      }
      case 'host.video.webviewClearSession': {
        requirePermission('host.video.extract');
        if (!options.clearVideoWebviewSession) {
          throw new RpcDispatchError(
            'HOST_VIDEO_WEBVIEW_UNAVAILABLE',
            'Video external webview is unavailable'
          );
        }
        const partition = validateVideoWebviewClearParams(request.params);
        try {
          await options.clearVideoWebviewSession(partition);
          return { cleared: true };
        } catch (reason) {
          throw serviceError(reason);
        }
      }
      case 'host.network.diagnostics':
        return dispatchNetworkRequest(request);
      case 'host.ai.pickAttachment': {
        requirePermission('host.ai.chat');
        exactRecord(request.params, [], 'params');
        if (!options.pickAiAttachment) {
          throw new RpcDispatchError(
            'HOST_AI_ATTACHMENT_PICK_UNAVAILABLE',
            'AI attachment selection is unavailable'
          );
        }
        const selected = await options.pickAiAttachment();
        if (!selected) return { cancelled: true };
        if (
          !isAiImageMime(selected.mime)
          || !aiAttachmentMatchesMime(selected.path, selected.mime)
          || selected.name.length === 0
          || selected.name.length > 256
        ) {
          throw new RpcDispatchError(
            'HOST_AI_ATTACHMENT_TYPE_INVALID',
            'Selected AI attachment type is not allowed',
            -32003
          );
        }
        const token = `host-ai-attachment:${crypto.randomUUID()}`;
        aiAttachments.set(token, selected);
        return { cancelled: false, token, name: selected.name, mime: selected.mime };
      }
      case 'host.ai.chat':
        return dispatchAiRequest(request);
      default:
        throw new RpcDispatchError('HOST_METHOD_NOT_FOUND', 'Host API method was not found', -32601);
    }
  }

  async function dispatchHttpRequest(
    request: RpcRequest,
    permission: string,
    allows: (method: string) => boolean
  ) {
    requirePermission(permission);
    if (!options.requestNativeService) {
      throw new RpcDispatchError('NATIVE_SERVICE_NOT_CONNECTED', 'Native service is unavailable');
    }
    const params = asRecord(request.params);
    const method = requiredString(params.method, 'method', 128);
    if (!allows(method)) {
      throw new RpcDispatchError(
        'HOST_HTTP_METHOD_DENIED',
        `HTTP service method is not allowed for ${permission}`,
        -32003
      );
    }
    if (!Object.prototype.hasOwnProperty.call(params, 'params')) throw invalidParams('params');
    try {
      return await options.requestNativeService(
        method,
        method === 'http.send' ? resolveSelectedFiles(params.params, selectedFiles) : params.params
      );
    } catch (reason) {
      throw serviceError(reason);
    }
  }

  async function dispatchDownloadRequest(request: RpcRequest) {
    requirePermission('host.download.tasks');
    if (!options.requestNativeService) {
      throw new RpcDispatchError('NATIVE_SERVICE_NOT_CONNECTED', 'Native service is unavailable');
    }
    const params = asRecord(request.params);
    const method = requiredString(params.method, 'method', 128);
    if (!DOWNLOAD_TASK_METHODS.has(method)) {
      throw new RpcDispatchError(
        'HOST_DOWNLOAD_METHOD_DENIED',
        'Download service method is not allowed for host.download.tasks',
        -32003
      );
    }
    if (!Object.prototype.hasOwnProperty.call(params, 'params')) throw invalidParams('params');
    try {
      return await options.requestNativeService(method, params.params);
    } catch (reason) {
      throw serviceError(reason);
    }
  }

  async function dispatchClipboardRequest(request: RpcRequest) {
    requirePermission('host.clipboard.history');
    if (!options.requestNativeService) {
      throw new RpcDispatchError('NATIVE_SERVICE_NOT_CONNECTED', 'Native service is unavailable');
    }
    const params = asRecord(request.params);
    const method = requiredString(params.method, 'method', 128);
    if (!CLIPBOARD_HISTORY_METHODS.has(method)) {
      throw new RpcDispatchError(
        'HOST_CLIPBOARD_METHOD_DENIED',
        'Clipboard service method is not allowed for host.clipboard.history',
        -32003
      );
    }
    if (!Object.prototype.hasOwnProperty.call(params, 'params')) throw invalidParams('params');
    try {
      const serviceParams = validateClipboardParams(method, params.params);
      const result = await options.requestNativeService(method, serviceParams);
      assertClipboardResult(method, result);
      return result;
    } catch (reason) {
      throw reason instanceof RpcDispatchError ? reason : serviceError(reason);
    }
  }

  async function dispatchTemplateRequest(request: RpcRequest) {
    requirePermission('host.template.project');
    if (!options.requestNativeService) {
      throw new RpcDispatchError('NATIVE_SERVICE_NOT_CONNECTED', 'Native service is unavailable');
    }
    const params = asRecord(request.params);
    const method = requiredString(params.method, 'method', 128);
    if (!TEMPLATE_PROJECT_METHODS.has(method)) {
      throw new RpcDispatchError(
        'HOST_TEMPLATE_METHOD_DENIED',
        'Template service method is not allowed for host.template.project',
        -32003
      );
    }
    if (!Object.prototype.hasOwnProperty.call(params, 'params')) throw invalidParams('params');
    try {
      const serviceParams = resolveTemplateSelections(
        method,
        params.params,
        templateSelections,
        consumedTemplateTokens
      );
      const result = await options.requestNativeService(method, serviceParams);
      if (method.startsWith('template.batch.')) {
        assertTemplateResultHasNoPaths(result);
      }
      return result;
    } catch (reason) {
      throw reason instanceof RpcDispatchError ? reason : templateServiceError(reason);
    }
  }

  function requireAuxiliaryPresentation(presentation: 'floatingPin' | 'fullscreenOverlay') {
    requirePermission('host.ui.auxiliary');
    if (!options.windowId || options.app.windows[options.windowId]?.presentation !== presentation) {
      throw uiUnavailable();
    }
  }

  async function dispatchVideoRequest(request: RpcRequest) {
    requirePermission('host.video.extract');
    if (!options.requestNativeService) {
      throw new RpcDispatchError('NATIVE_SERVICE_NOT_CONNECTED', 'Native service is unavailable');
    }
    const params = asRecord(request.params);
    const method = requiredString(params.method, 'method', 128);
    if (!Object.prototype.hasOwnProperty.call(params, 'params')) throw invalidParams('params');

    if (method === 'video.media.download') {
      const downloadParams = validateVideoDownloadParams(params.params);
      try {
        return await options.requestNativeService(method, downloadParams);
      } catch (reason) {
        throw serviceError(reason);
      }
    }

    const allowedHosts = VIDEO_EXTRACT_HOSTS[method];
    if (!allowedHosts) {
      throw new RpcDispatchError(
        'HOST_VIDEO_METHOD_DENIED',
        'Video service method is not allowed for host.video.extract',
        -32003
      );
    }
    const serviceParams = asRecord(params.params);
    const allowedParams = method === 'video.youtube.extract'
      ? new Set(['url', 'proxy'])
      : new Set(['url']);
    if (Object.keys(serviceParams).some((key) => !allowedParams.has(key))) {
      throw invalidParams('params');
    }
    validateHttpUrl(serviceParams.url, 'params.url', allowedHosts, 8192);
    if (method === 'video.youtube.extract' && serviceParams.proxy != null) {
      validateProxyUrl(serviceParams.proxy, 'params.proxy');
    } else if (method !== 'video.youtube.extract' && Object.prototype.hasOwnProperty.call(serviceParams, 'proxy')) {
      throw invalidParams('params.proxy');
    }
    try {
      return await options.requestNativeService(method, serviceParams);
    } catch (reason) {
      throw serviceError(reason);
    }
  }

  function imageInvalid() { return new RpcDispatchError('IMAGE_INVALID_PARAMS', 'Invalid image request parameters', -32602); }
  function requireImageApp() {
    if (options.app.appId !== 'com.attson.image' || !options.app.enabled || !options.app.nativeService
      || options.app.nativeService.lifecycle !== 'background'
      || !options.app.permissions.some(permission => permission === 'host.image.process' || permission === 'host.image.capture')) {
      throw new RpcDispatchError('HOST_PERMISSION_DENIED', 'Image service permission is not granted', -32003);
    }
  }
  async function resolveImageResource(resourceId: string): Promise<unknown> {
    return dispatch({ jsonrpc: '2.0', apiVersion, appId: options.app.appId, id: '', method: 'host.resources.resolve', params: { resourceId } }, () => {});
  }

  function hasReleasedImageResource(value: unknown): boolean {
    if (!value || typeof value !== 'object') return false;
    const object = value as Record<string, unknown>;
    return typeof object.resourceId === 'string' && releasedImageResources.has(object.resourceId)
      || Object.values(object).some(hasReleasedImageResource);
  }

  async function forwardImageEvent(event: Record<string, unknown>) {
    try {
      let params: unknown = event;
      if (event.type === 'image.resource.release') {
        await dispatch({ jsonrpc: '2.0', apiVersion, appId: options.app.appId, id: '', method: 'host.resources.release', params: { resourceId: event.resourceId } }, () => {});
      } else if (event.type === 'image.recording.completed') {
        const { type, ...resource } = event;
        params = { type, ...await publicImageResult('image.recording.stop', resource, resolveImageResource) as Record<string, unknown> };
      }
      if (event.type !== 'image.resource.release' && hasReleasedImageResource(params)) return;
      post({ jsonrpc: '2.0', apiVersion, appId: options.app.appId, method: 'host.image.event', params });
    } catch { /* An unavailable or revoked resource must not reach the destination. */ }
  }

  async function forwardImagePin(payload: unknown, revision: number) {
    try {
      const input = exactRecord(payload, ['resourceId'], 'payload');
      const frame = await resolveImageResource(requiredString(input.resourceId, 'resourceId', 128)) as Record<string, unknown>;
      if (typeof frame.mime !== 'string' || !frame.mime.startsWith('image/')) return;
      const { resourceId, url, ...metadata } = frame;
      const resource = { resourceId, ...metadata, resourceUrl: url };
      if (revision !== pinActivationRevision || releasedImageResources.has(String(resourceId))) return;
      post({ jsonrpc: '2.0', apiVersion, appId: options.app.appId, method: 'host.ui.activated', params: { windowId: 'pin', payload: resource } });
    } catch { /* Pin activations require a live image in this frame. */ }
  }
  async function dispatchNetworkRequest(request: RpcRequest) {
    requirePermission('host.network.diagnostics');
    if (!options.requestNativeService) {
      throw new RpcDispatchError('NATIVE_SERVICE_NOT_CONNECTED', 'Native service is unavailable');
    }
    const params = exactRecord(request.params, ['method', 'params'], 'params');
    const method = requiredString(params.method, 'method', 128);
    if (!NETWORK_DIAGNOSTIC_METHODS.has(method)) {
      throw new RpcDispatchError(
        'HOST_NETWORK_METHOD_DENIED',
        'Network service method is not allowed for host.network.diagnostics',
        -32003
      );
    }
    if (!Object.prototype.hasOwnProperty.call(params, 'params')) throw invalidParams('params');
    const serviceParams = validateNetworkParams(method, params.params);
    try {
      return await options.requestNativeService(method, serviceParams);
    } catch (reason) {
      throw networkServiceError(reason);
    }
  }

  async function dispatchAiRequest(request: RpcRequest) {
    requirePermission('host.ai.chat');
    if (!options.requestNativeService) {
      throw new RpcDispatchError('NATIVE_SERVICE_NOT_CONNECTED', 'Native service is unavailable');
    }
    const params = exactRecord(request.params, ['method', 'params'], 'params');
    const method = requiredString(params.method, 'method', 128);
    if (!AI_CHAT_METHODS.has(method)) {
      throw new RpcDispatchError(
        'HOST_AI_METHOD_DENIED',
        'AI service method is not allowed for host.ai.chat',
        -32003
      );
    }
    if (!Object.prototype.hasOwnProperty.call(params, 'params')) throw invalidParams('params');
    let serviceParams: unknown = asRecord(params.params);
    if (messageBytes(serviceParams) > AI_MAX_PARAMS_BYTES) throw invalidParams('params');
    if (method === 'ai.attachments.import') {
      const attachment = exactRecord(serviceParams, ['token', 'name', 'mime'], 'params');
      const token = requiredString(attachment.token, 'params.token', 256);
      if (consumedAiAttachmentTokens.has(token)) {
        throw new RpcDispatchError(
          'HOST_AI_ATTACHMENT_TOKEN_USED',
          'AI attachment token has already been consumed',
          -32003
        );
      }
      const selected = aiAttachments.get(token);
      if (!selected) {
        throw new RpcDispatchError(
          'HOST_AI_ATTACHMENT_TOKEN_REQUIRED',
          'AI attachments must be selected through the host',
          -32003
        );
      }
      if (attachment.name !== selected.name || attachment.mime !== selected.mime) {
        throw invalidParams('params');
      }
      aiAttachments.delete(token);
      consumedAiAttachmentTokens.add(token);
      serviceParams = {
        sourcePath: selected.path,
        name: selected.name,
        mime: selected.mime
      };
    }
    try {
      return await options.requestNativeService(method, serviceParams);
    } catch (reason) {
      throw aiServiceError(reason);
    }
  }

  function notifyNativeServiceEvent(event: unknown) {
    if (!handshaken || terminated || apiVersion !== '2.0') return;
    if (options.app.appId === 'com.attson.image') {
      const clean = publicImageEvent(event) as Record<string, unknown> | null;
      if (!clean || !options.app.enabled) return;
      if (clean.type !== 'image.resource.release' && !options.app.permissions.includes('host.image.capture')) return;
      void forwardImageEvent(clean);
      return;
    }
    const method = nativeServiceEventMethod(event, options.app.permissions);
    if (!method) return;
    const params = method === 'host.clipboard.historyChanged'
      ? {
          type: 'clipboard.history.changed',
          revision: (event as Record<string, unknown>).revision
        }
      : event;
    post({
      jsonrpc: '2.0',
      apiVersion,
      appId: options.app.appId,
      method,
      params
    });
  }

  options.port.onmessage = (event) => {
    if (terminated) return;
    const message = event.data;
    if (messageBytes(message) > maxMessageBytes) {
      if (isRequest(message)) {
        failure(
          message.id,
          new RpcDispatchError('HOST_MESSAGE_TOO_LARGE', 'Host API message is too large', -32002)
        );
      }
      return;
    }
    if (
      !isRequestLike(message) ||
      message.jsonrpc !== '2.0' ||
      message.apiVersion !== apiVersion ||
      message.appId !== options.app.appId
    ) {
      if (isRequest(message)) {
        failure(
          message.id,
          new RpcDispatchError('HOST_REQUEST_INVALID', 'Host API request is invalid', -32600)
        );
      }
      return;
    }
    if (!('id' in message)) {
      if (message.method === '$/cancelRequest') {
        if (options.app.appId === 'com.attson.image' && (!message.params || typeof message.params !== 'object' || Array.isArray(message.params) || Object.keys(message.params).length !== 1 || !Object.hasOwn(message.params, 'id'))) return;
        const id = asRecord(message.params).id;
        if (typeof id === 'string' && (options.app.appId !== 'com.attson.image' || pendingImageRequests.has(id))) cancelled.add(id);
      }
      return;
    }
    if (options.app.appId === 'com.attson.image') {
      if (typeof message.id !== 'string' || !/^[A-Za-z0-9_-]{1,128}$/.test(message.id) || pendingImageRequests.has(message.id) || pendingImageRequests.size >= 64) {
        failure(message.id, new RpcDispatchError('HOST_REQUEST_INVALID', 'Host API request is invalid', -32600));
        return;
      }
      pendingImageRequests.add(message.id);
    }
    let acceptedActivation: AcceptedAppActivation | undefined;
    void dispatch(message, (activation) => {
      acceptedActivation = activation;
    })
      .then((result) => {
        if (cancelled.delete(message.id) || terminated) {
          acceptedActivation?.discard();
          return;
        }
        success(message.id, result);
        acceptedActivation?.commit();
        if (message.method === 'host.handshake') options.onHandshake?.();
      })
      .catch((reason) => {
        acceptedActivation?.discard();
        if (cancelled.delete(message.id) || terminated) return;
        failure(
          message.id,
          reason instanceof RpcDispatchError
            ? reason
            : new RpcDispatchError('HOST_INTERNAL_ERROR', 'Host API request failed')
        );
      })
      .finally(() => pendingImageRequests.delete(message.id));
  };
  options.port.start();

  return {
    sessionId,
    correlationId,
    notifyTheme(theme) {
      if (!handshaken || terminated || !options.app.permissions.includes('host.theme.read')) return;
      post({
        jsonrpc: '2.0',
        apiVersion,
        appId: options.app.appId,
        method: 'host.theme.changed',
        params: { theme }
      });
    },
    notifyNativeServiceEvent,
    notifyActivated(payload) {
      if (!handshaken || terminated || !options.windowId) return;
      if (messageBytes(payload) > AUXILIARY_PAYLOAD_MAX_BYTES) return;
      if (options.app.appId === 'com.attson.image' && options.windowId === 'pin') {
        if (options.app.enabled && options.app.permissions.includes('host.image.capture')) void forwardImagePin(payload, ++pinActivationRevision);
        return;
      }
      post({
        jsonrpc: '2.0',
        apiVersion,
        appId: options.app.appId,
        method: 'host.ui.activated',
        params: { windowId: options.windowId, payload }
      });
    },
    notifyAppActivated(activation) {
      if (!handshaken || terminated) return;
      if (messageBytes(activation.payload) > AUXILIARY_PAYLOAD_MAX_BYTES) return;
      post({
        jsonrpc: '2.0',
        apiVersion,
        appId: options.app.appId,
        method: 'host.app.activated',
        params: activation
      });
    },
    terminate() {
      if (terminated) return;
      terminated = true;
      cancelled.clear();
      pendingImageRequests.clear();
      selectedFiles.clear();
      templateSelections.clear();
      consumedTemplateTokens.clear();
      options.port.onmessage = null;
      options.port.close();
    }
  };
}

function validateClipboardParams(method: string, value: unknown): unknown {
  if (method !== 'clipboard.history.list') return value;
  const params = asRecord(value);
  if (
    params.limit !== undefined
    && (!Number.isSafeInteger(params.limit)
      || (params.limit as number) < 1
      || (params.limit as number) > CLIPBOARD_LIST_MAX_ITEMS)
  ) {
    throw invalidParams('params.limit');
  }
  return params;
}

function validResourceDimensions(width: unknown, height: unknown): boolean {
  if (width === undefined && height === undefined) return true;
  if (width === 0 && height === 0) return true;
  return Number.isInteger(width) && Number.isInteger(height)
    && Number(width) > 0 && Number(height) > 0 && Number(width) <= 32768 && Number(height) <= 32768
    && Number(width) * Number(height) <= 100_000_000;
}

function assertClipboardResult(method: string, value: unknown) {
  if (method === 'clipboard.history.list') {
    const items = Array.isArray(value)
      ? value
      : (typeof value === 'object' && value !== null && Array.isArray((value as { items?: unknown }).items)
          ? (value as { items: unknown[] }).items
          : null);
    if (!items || items.length > CLIPBOARD_LIST_MAX_ITEMS) {
      throw invalidClipboardResult();
    }
  }

  const pending = [value];
  while (pending.length) {
    const current = pending.pop();
    if (Array.isArray(current)) {
      pending.push(...current);
      continue;
    }
    if (typeof current !== 'object' || current === null) continue;
    for (const [key, nested] of Object.entries(current)) {
      const normalized = key.toLowerCase();
      if (
        normalized === 'assetpath'
        || normalized === 'asseturl'
        || normalized === 'databasepath'
        || normalized === 'dbpath'
        || normalized === 'cachepath'
      ) {
        throw invalidClipboardResult();
      }
      if (
        normalized === 'previewdataurl'
        && nested !== null
        && (typeof nested !== 'string'
          || !/^data:image\/(?:png|jpeg|webp);base64,[A-Za-z0-9+/]*={0,2}$/.test(nested)
          || new TextEncoder().encode(nested).byteLength > CLIPBOARD_PREVIEW_MAX_BYTES)
      ) {
        throw invalidClipboardResult();
      }
      pending.push(nested);
    }
  }
}

function invalidClipboardResult() {
  return new RpcDispatchError(
    'HOST_CLIPBOARD_RESPONSE_INVALID',
    'Clipboard service response violates the public data contract',
    -32003
  );
}

function assertTemplateResultHasNoPaths(value: unknown) {
  const pending = [value];
  while (pending.length) {
    const current = pending.pop();
    if (Array.isArray(current)) {
      pending.push(...current);
      continue;
    }
    if (typeof current === 'string') {
      if (containsAbsolutePath(current)) {
        throw new RpcDispatchError(
          'HOST_TEMPLATE_PATH_EXPOSED',
          'Template service responses must not expose local paths',
          -32003
        );
      }
      continue;
    }
    if (typeof current !== 'object' || current === null) continue;
    for (const [key, nested] of Object.entries(current)) {
      const normalized = key.toLowerCase();
      if (normalized === 'path' || normalized.endsWith('path') || normalized === 'targetdirectory') {
        throw new RpcDispatchError(
          'HOST_TEMPLATE_PATH_EXPOSED',
          'Template service responses must not expose local paths',
          -32003
        );
      }
      pending.push(nested);
    }
  }
}

function containsAbsolutePath(value: string): boolean {
  return /file:\/\//i.test(value)
    || /(?:^|[\s"'(=])\/(?!\/)/.test(value)
    || /(?:^|[\s"'(=])[A-Za-z]:[\\/]/.test(value)
    || /(?:^|[\s"'(=])\\\\[^\\]/.test(value);
}

function templateFileMatchesKind(
  path: string,
  kind: HostTemplateFilePickRequest['kind']
): boolean {
  const fileName = path.split(/[\\/]/).pop()?.toLowerCase() ?? '';
  return kind === 'psd'
    ? fileName.endsWith('.psd')
    : ['.png', '.jpg', '.jpeg', '.webp'].some((extension) => fileName.endsWith(extension));
}

function resolveTemplateSelections(
  method: string,
  value: unknown,
  selections: Map<
    string,
    HostSelectedPath & { kind: HostTemplateFilePickRequest['kind'] | 'directory' }
  >,
  consumed: Set<string>
): Record<string, unknown> {
  const params = asRecord(value);
  if (method === 'template.psd.import' || method === 'template.assets.import') {
    const token = requiredString(params.fileToken, 'params.fileToken', 256);
    const expected = method === 'template.psd.import' ? 'psd' : 'image';
    const selected = consumeTemplateSelection(token, expected, selections, consumed);
    const { fileToken: _, ...rest } = params;
    return { ...rest, sourcePath: selected.path };
  }
  if (method === 'template.batch.sources.register') {
    if (!Array.isArray(params.fileTokens) || params.fileTokens.length === 0) {
      throw invalidParams('params.fileTokens');
    }
    const tokens = params.fileTokens.map((token, index) =>
      requiredString(token, `params.fileTokens[${index}]`, 256)
    );
    if (new Set(tokens).size !== tokens.length) throw invalidParams('params.fileTokens');
    const selected = tokens.map((token) =>
      inspectTemplateSelection(token, 'image', selections, consumed)
    );
    for (const token of tokens) {
      selections.delete(token);
      consumed.add(token);
    }
    const { fileTokens: _, ...rest } = params;
    return { ...rest, sourcePaths: selected.map((file) => file.path) };
  }
  if (method === 'template.batch.save') {
    const token = requiredString(params.directoryToken, 'params.directoryToken', 256);
    const selected = consumeTemplateSelection(token, 'directory', selections, consumed);
    const { directoryToken: _, ...rest } = params;
    return { ...rest, targetDirectory: selected.path };
  }
  return params;
}

function inspectTemplateSelection(
  token: string,
  expected: HostTemplateFilePickRequest['kind'] | 'directory',
  selections: Map<
    string,
    HostSelectedPath & { kind: HostTemplateFilePickRequest['kind'] | 'directory' }
  >,
  consumed: Set<string>
) {
  if (consumed.has(token)) {
    throw new RpcDispatchError(
      'HOST_TEMPLATE_TOKEN_CONSUMED',
      'Template selection token has already been consumed',
      -32003
    );
  }
  const selected = selections.get(token);
  if (!selected) {
    throw new RpcDispatchError(
      'HOST_TEMPLATE_TOKEN_REQUIRED',
      'Template files and directories must be selected through the host',
      -32003
    );
  }
  if (selected.kind !== expected) {
    throw new RpcDispatchError(
      'HOST_TEMPLATE_TOKEN_TYPE_MISMATCH',
      'Template selection token has the wrong type',
      -32003
    );
  }
  return selected;
}

function consumeTemplateSelection(
  token: string,
  expected: HostTemplateFilePickRequest['kind'] | 'directory',
  selections: Map<
    string,
    HostSelectedPath & { kind: HostTemplateFilePickRequest['kind'] | 'directory' }
  >,
  consumed: Set<string>
) {
  const selected = inspectTemplateSelection(token, expected, selections, consumed);
  selections.delete(token);
  consumed.add(token);
  return selected;
}

function nativeServiceEventMethod(event: unknown, permissions: string[]): string | null {
  if (typeof event !== 'object' || event === null || Array.isArray(event)) return null;
  const payload = event as Record<string, unknown>;
  if (
    permissions.includes('host.http.stream')
    && typeof payload.sessionId === 'string'
    && Number.isSafeInteger(payload.generation)
    && Object.prototype.hasOwnProperty.call(payload, 'message')
  ) {
    return 'host.http.streamEvent';
  }
  if (
    permissions.includes('host.download.tasks')
    && typeof payload.id === 'string'
    && ['queued', 'running', 'completed', 'failed', 'cancelled'].includes(String(payload.status))
    && typeof payload.progress === 'number'
    && Number.isFinite(payload.progress)
  ) {
    return 'host.download.taskEvent';
  }
  if (
    permissions.includes('host.clipboard.history')
    && payload.type === 'clipboard.history.changed'
    && Number.isSafeInteger(payload.revision)
    && Number(payload.revision) >= 0
  ) {
    return 'host.clipboard.historyChanged';
  }
  if (permissions.includes('host.ai.chat') && isAiMessageEvent(payload)) {
    return 'host.ai.messageEvent';
  }
  return null;
}

function isAiMessageEvent(payload: Record<string, unknown>) {
  if (
    !isBoundedText(payload.sessionId, 128)
    || !isBoundedText(payload.messageId, 128)
    || !Number.isSafeInteger(payload.sequence)
    || Number(payload.sequence) < 1
  ) return false;
  if (payload.type === 'ai.message.delta') {
    return hasExactFields(payload, ['type', 'sessionId', 'messageId', 'sequence', 'text'])
      && typeof payload.text === 'string'
      && textBytes(payload.text) <= AI_MAX_DELTA_BYTES;
  }
  if (payload.type === 'ai.message.finished') {
    return hasExactFields(payload, [
      'type', 'sessionId', 'messageId', 'sequence', 'status',
      'promptTokens', 'completionTokens', 'error'
    ])
      && typeof payload.status === 'string'
      && ['done', 'error', 'cancelled'].includes(payload.status)
      && isNonnegativeSafeInteger(payload.promptTokens)
      && isNonnegativeSafeInteger(payload.completionTokens)
      && (payload.status === 'error'
        ? (
          typeof payload.error === 'string'
          && /^AI_[A-Z0-9_]{1,112}$/.test(payload.error)
          && textBytes(payload.error) <= AI_MAX_ERROR_BYTES
        )
        : payload.error === null);
  }
  return false;
}

function hasExactFields(value: Record<string, unknown>, fields: readonly string[]) {
  const expected = new Set(fields);
  return Object.keys(value).length === expected.size
    && Object.keys(value).every((field) => expected.has(field));
}

function isBoundedText(value: unknown, maximum: number) {
  return typeof value === 'string' && value.length > 0 && [...value].length <= maximum;
}

function isNonnegativeSafeInteger(value: unknown) {
  return Number.isSafeInteger(value) && Number(value) >= 0;
}

function textBytes(value: string) {
  return new TextEncoder().encode(value).byteLength;
}

function isAiImageMime(value: unknown): value is HostAiAttachment['mime'] {
  return value === 'image/png' || value === 'image/jpeg' || value === 'image/webp';
}

function aiAttachmentMatchesMime(path: string, mime: HostAiAttachment['mime']) {
  const extension = path.split('.').pop()?.toLowerCase();
  return mime === 'image/png'
    ? extension === 'png'
    : mime === 'image/webp'
      ? extension === 'webp'
      : extension === 'jpg' || extension === 'jpeg';
}

function resolveSelectedFiles(value: unknown, selectedFiles: Map<string, string>): unknown {
  const params = asRecord(value);
  const request = asRecord(params.request);
  if (request.bodyType !== 'multipart') return value;
  if (!Array.isArray(request.multipartFields)) throw invalidParams('params.request.multipartFields');
  const multipartFields = request.multipartFields.map((value) => {
    const field = asRecord(value);
    if (field.kind !== 'file' || field.enabled === false) return field;
    const token = requiredString(field.value, 'params.request.multipartFields.value', 256);
    const path = selectedFiles.get(token);
    if (!path) {
      throw new RpcDispatchError(
        'HOST_HTTP_FILE_TOKEN_REQUIRED',
        'Multipart files must be selected through the host',
        -32003
      );
    }
    return { ...field, value: path };
  });
  return { ...params, request: { ...request, multipartFields } };
}

function messageBytes(value: unknown): number {
  try {
    return new TextEncoder().encode(JSON.stringify(value)).byteLength;
  } catch {
    return Number.POSITIVE_INFINITY;
  }
}

function isRequestLike(value: unknown): value is RpcRequest | RpcNotification {
  if (typeof value !== 'object' || value === null) return false;
  const request = value as Partial<RpcRequest>;
  return typeof request.method === 'string' && 'params' in request;
}

function isRequest(value: unknown): value is RpcRequest {
  return isRequestLike(value) && typeof (value as Partial<RpcRequest>).id === 'string';
}

function asRecord(value: unknown): Record<string, unknown> {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    throw invalidParams('params');
  }
  return value as Record<string, unknown>;
}

function exactRecord(value: unknown, fields: readonly string[], field: string) {
  const record = asRecord(value);
  const allowed = new Set(fields);
  if (Object.keys(record).some((key) => !allowed.has(key))) throw invalidParams(field);
  return record;
}

function validateNetworkParams(method: string, value: unknown): Record<string, unknown> {
  const fields = method === 'network.ping'
    ? ['host', 'count', 'timeoutSeconds']
    : method === 'network.ports.check'
      ? ['host', 'ports', 'timeoutMs']
      : ['host'];
  const params = exactRecord(value, fields, 'params');
  const host = validateNetworkHost(params.host);
  if (method === 'network.ping') {
    return {
      host,
      count: requiredInteger(params.count, 'params.count', 1, 20),
      timeoutSeconds: requiredInteger(params.timeoutSeconds, 'params.timeoutSeconds', 1, 30)
    };
  }
  if (method === 'network.ports.check') {
    const ports = requiredString(params.ports, 'params.ports', 8192).trim();
    validatePortSpec(ports);
    return {
      host,
      ports,
      timeoutMs: requiredInteger(params.timeoutMs, 'params.timeoutMs', 200, 15_000)
    };
  }
  return { host };
}

function validateNetworkHost(value: unknown) {
  if (typeof value !== 'string') throw invalidParams('params.host');
  const host = value.trim();
  if (
    host.length === 0
    || [...host].length > 253
    || host.startsWith('-')
    || [...host].some((character) => /\s/u.test(character) || isControlCharacter(character))
  ) {
    throw invalidParams('params.host');
  }
  return host;
}

function isControlCharacter(value: string) {
  const codePoint = value.codePointAt(0) ?? 0;
  return codePoint <= 0x1f || (codePoint >= 0x7f && codePoint <= 0x9f);
}

function requiredInteger(
  value: unknown,
  field: string,
  minimum: number,
  maximum: number
) {
  if (!Number.isInteger(value) || (value as number) < minimum || (value as number) > maximum) {
    throw invalidParams(field);
  }
  return value as number;
}

function validatePortSpec(spec: string) {
  if (spec.length === 0 || spec.length > 8192) throw invalidParams('params.ports');
  const ports = new Set<number>();
  for (const rawPart of spec.split(',')) {
    const part = rawPart.trim();
    if (part.length === 0) throw invalidParams('params.ports');
    const range = part.split('-');
    if (range.length > 2) throw invalidParams('params.ports');
    const start = parsePort(range[0]);
    const end = range.length === 2 ? parsePort(range[1]) : start;
    if (start > end) throw invalidParams('params.ports');
    for (let port = start; port <= end; port += 1) {
      ports.add(port);
      if (ports.size > 1000) throw invalidParams('params.ports');
    }
  }
}

function parsePort(value: string) {
  const normalized = value.trim();
  if (!/^\d+$/.test(normalized)) throw invalidParams('params.ports');
  const port = Number(normalized);
  if (!Number.isInteger(port) || port < 1 || port > 65_535) {
    throw invalidParams('params.ports');
  }
  return port;
}

function requiredString(value: unknown, field: string, maxLength: number): string {
  if (typeof value !== 'string' || value.length === 0 || value.length > maxLength) {
    throw invalidParams(field);
  }
  return value;
}

function optionalString(value: unknown, field: string, maxLength: number): string | undefined {
  if (value === undefined) return undefined;
  if (typeof value !== 'string' || value.length > maxLength) throw invalidParams(field);
  return value;
}

function requiredBoolean(value: unknown, field: string): boolean {
  if (typeof value !== 'boolean') throw invalidParams(field);
  return value;
}

const VIDEO_SAFE_TAG_RE = /^[a-z0-9_-]{1,32}$/;
const VIDEO_COOKIE_NAME_RE = /^[a-zA-Z0-9_.-]{1,128}$/;

function validateCredentialFreeHttpsUrl(value: unknown, field: string): string {
  const url = requiredString(value, field, 8192);
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    throw invalidParams(field);
  }
  if (
    parsed.protocol !== 'https:'
    || parsed.username.length > 0
    || parsed.password.length > 0
  ) {
    throw invalidParams(field);
  }
  return url;
}

function validateVideoWebviewOpenParams(value: unknown): {
  partition: 'douyin';
  url: string;
  title?: string;
  expectedCookies?: string[];
} {
  const record = exactRecord(value, ['partition', 'url', 'title', 'expectedCookies'], 'params');
  if (record.partition !== 'douyin') {
    throw invalidParams('params.partition');
  }
  const url = validateCredentialFreeHttpsUrl(record.url, 'params.url');
  const clean: {
    partition: 'douyin';
    url: string;
    title?: string;
    expectedCookies?: string[];
  } = { partition: 'douyin', url };
  if (record.title !== undefined) {
    if (typeof record.title !== 'string' || [...record.title].length > 120) {
      throw invalidParams('params.title');
    }
    clean.title = record.title;
  }
  if (record.expectedCookies !== undefined) {
    if (!Array.isArray(record.expectedCookies) || record.expectedCookies.length > 16) {
      throw invalidParams('params.expectedCookies');
    }
    const cookies: string[] = [];
    for (const item of record.expectedCookies) {
      if (typeof item !== 'string' || !VIDEO_COOKIE_NAME_RE.test(item)) {
        throw invalidParams('params.expectedCookies');
      }
      cookies.push(item);
    }
    clean.expectedCookies = cookies;
  }
  return clean;
}

function validateVideoWebviewExtractParams(value: unknown): {
  partition: 'douyin';
  url: string;
  profile: 'douyin-video';
  timeoutMs?: number;
} {
  const record = exactRecord(value, ['partition', 'url', 'profile', 'timeoutMs'], 'params');
  if (record.partition !== 'douyin') {
    throw invalidParams('params.partition');
  }
  if (record.profile !== 'douyin-video') {
    throw invalidParams('params.profile');
  }
  const url = validateCredentialFreeHttpsUrl(record.url, 'params.url');
  const clean: {
    partition: 'douyin';
    url: string;
    profile: 'douyin-video';
    timeoutMs?: number;
  } = { partition: 'douyin', url, profile: 'douyin-video' };
  if (record.timeoutMs !== undefined) {
    if (
      typeof record.timeoutMs !== 'number'
      || !Number.isSafeInteger(record.timeoutMs)
      || record.timeoutMs <= 0
    ) {
      throw invalidParams('params.timeoutMs');
    }
    clean.timeoutMs = record.timeoutMs;
  }
  return clean;
}

function validateVideoWebviewClearParams(value: unknown): 'douyin' {
  const record = exactRecord(value, ['partition'], 'params');
  if (record.partition !== 'douyin') {
    throw invalidParams('params.partition');
  }
  return 'douyin';
}

function validateVideoWebviewExtractResponse(value: unknown):
  | { status: 'ok'; title: string; mediaUrl: string }
  | { status: 'auth_required'; message: string } {
  const raw = asRecord(value);
  if (raw.status === 'ok') {
    if (typeof raw.title !== 'string' || typeof raw.mediaUrl !== 'string' || raw.mediaUrl.length > 8192) {
      throw new RpcDispatchError(
        'HOST_VIDEO_WEBVIEW_RESPONSE_INVALID',
        'Video webview extraction response is invalid'
      );
    }
    let parsed: URL;
    try {
      parsed = new URL(raw.mediaUrl);
    } catch {
      throw new RpcDispatchError(
        'HOST_VIDEO_WEBVIEW_RESPONSE_INVALID',
        'Video webview extraction media URL is invalid'
      );
    }
    if (
      (parsed.protocol !== 'http:' && parsed.protocol !== 'https:')
      || parsed.username.length > 0
      || parsed.password.length > 0
    ) {
      throw new RpcDispatchError(
        'HOST_VIDEO_WEBVIEW_RESPONSE_INVALID',
        'Video webview extraction media URL is not allowed'
      );
    }
    return { status: 'ok', title: raw.title, mediaUrl: raw.mediaUrl };
  }
  if (raw.status === 'auth_required' && typeof raw.message === 'string') {
    return { status: 'auth_required', message: raw.message };
  }
  throw new RpcDispatchError(
    'HOST_VIDEO_WEBVIEW_RESPONSE_INVALID',
    'Video webview extraction response is invalid'
  );
}

function validateVideoPreviewParams(value: unknown): { url: string; platform?: string } {
  const record = asRecord(value);
  const allowedKeys = new Set(['url', 'platform']);
  if (Object.keys(record).some((key) => !allowedKeys.has(key))) {
    throw invalidParams('params');
  }
  const url = requiredString(record.url, 'params.url', 8192);
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    throw invalidParams('params.url');
  }
  if (
    parsed.protocol !== 'https:'
    || parsed.username.length > 0
    || parsed.password.length > 0
  ) {
    throw invalidParams('params.url');
  }
  if (record.platform !== undefined) {
    if (typeof record.platform !== 'string' || !VIDEO_SAFE_TAG_RE.test(record.platform)) {
      throw invalidParams('params.platform');
    }
    return { url, platform: record.platform };
  }
  return { url };
}

function validateVideoDownloadParams(value: unknown): { items: Array<Record<string, unknown>> } {
  const record = exactRecord(value, ['items'], 'params');
  if (!Array.isArray(record.items) || record.items.length === 0 || record.items.length > 100) {
    throw invalidParams('params.items');
  }
  const items = record.items.map((rawItem, index) => {
    const field = `params.items[${index}]`;
    const item = asRecord(rawItem);
    const allowedKeys = new Set(['url', 'filenameHint', 'platform', 'kind']);
    if (Object.keys(item).some((key) => !allowedKeys.has(key))) {
      throw invalidParams(field);
    }
    const url = requiredString(item.url, `${field}.url`, 8192);
    let parsed: URL;
    try {
      parsed = new URL(url);
    } catch {
      throw invalidParams(`${field}.url`);
    }
    if (
      (parsed.protocol !== 'http:' && parsed.protocol !== 'https:')
      || parsed.username.length > 0
      || parsed.password.length > 0
    ) {
      throw invalidParams(`${field}.url`);
    }
    const clean: Record<string, unknown> = { url };
    if (item.filenameHint !== undefined) {
      if (typeof item.filenameHint !== 'string' || item.filenameHint.length > 256) {
        throw invalidParams(`${field}.filenameHint`);
      }
      clean.filenameHint = item.filenameHint;
    }
    if (item.platform !== undefined) {
      if (typeof item.platform !== 'string' || !VIDEO_SAFE_TAG_RE.test(item.platform)) {
        throw invalidParams(`${field}.platform`);
      }
      clean.platform = item.platform;
    }
    if (item.kind !== undefined) {
      if (typeof item.kind !== 'string' || !VIDEO_SAFE_TAG_RE.test(item.kind)) {
        throw invalidParams(`${field}.kind`);
      }
      clean.kind = item.kind;
    }
    return clean;
  });
  return { items };
}

function validateHttpUrl(
  value: unknown,
  field: string,
  allowedHosts: ReadonlySet<string>,
  maxLength: number
) {
  const url = requiredString(value, field, maxLength);
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    throw invalidParams(field);
  }
  if (
    (parsed.protocol !== 'http:' && parsed.protocol !== 'https:')
    || parsed.username.length > 0
    || parsed.password.length > 0
    || !allowedHosts.has(parsed.hostname.toLowerCase())
  ) {
    throw invalidParams(field);
  }
}

function validateProxyUrl(value: unknown, field: string) {
  const proxy = requiredString(value, field, 2048);
  if (new TextEncoder().encode(proxy).byteLength > 2048) throw invalidParams(field);
  let parsed: URL;
  try {
    parsed = new URL(proxy);
  } catch {
    throw invalidParams(field);
  }
  if (
    !['http:', 'https:', 'socks5:'].includes(parsed.protocol)
    || parsed.username.length > 0
    || parsed.password.length > 0
  ) {
    throw invalidParams(field);
  }
}

function invalidParams(field: string) {
  return new RpcDispatchError('HOST_INVALID_PARAMS', `Invalid Host API parameter: ${field}`, -32602);
}

function serviceError(reason: unknown) {
  if (reason instanceof RpcDispatchError) return reason;
  if (typeof reason === 'object' && reason !== null) {
    const error = reason as { code?: unknown; message?: unknown };
    if (typeof error.code === 'string' && typeof error.message === 'string') {
      return new RpcDispatchError(error.code, error.message);
    }
  }
  return new RpcDispatchError('NATIVE_SERVICE_REQUEST_FAILED', 'Native service request failed');
}

function templateServiceError(reason: unknown) {
  if (typeof reason === 'object' && reason !== null) {
    const error = reason as { code?: unknown };
    if (typeof error.code === 'string' && /^[A-Z][A-Z0-9_]{0,127}$/.test(error.code)) {
      return new RpcDispatchError(error.code, 'Template service request failed');
    }
  }
  return new RpcDispatchError('NATIVE_SERVICE_REQUEST_FAILED', 'Template service request failed');
}
function uiUnavailable() {
  return new RpcDispatchError('HOST_UI_UNAVAILABLE', 'Control is unavailable for the current auxiliary window');
}

function boundedNumber(value: unknown, min: number, max: number): number {
  if (typeof value !== 'number' || !Number.isFinite(value) || value < min || value > max) throw invalidParams('geometry');
  return value;
}

function networkServiceError(reason: unknown) {
  if (typeof reason === 'object' && reason !== null) {
    const error = reason as { code?: unknown };
    if (
      typeof error.code === 'string'
      && /^(?:NETWORK|NATIVE_SERVICE)_[A-Z0-9_]{1,112}$/.test(error.code)
    ) {
      return new RpcDispatchError(error.code, 'Network diagnostics request failed');
    }
  }
  return new RpcDispatchError(
    'NATIVE_SERVICE_REQUEST_FAILED',
    'Network diagnostics request failed'
  );
}

function aiServiceError(reason: unknown) {
  if (typeof reason === 'object' && reason !== null) {
    const error = reason as { code?: unknown };
    if (
      typeof error.code === 'string'
      && /^(?:AI|NATIVE_SERVICE)_[A-Z0-9_]{1,112}$/.test(error.code)
    ) {
      return new RpcDispatchError(error.code, 'AI service request failed');
    }
  }
  return new RpcDispatchError('NATIVE_SERVICE_REQUEST_FAILED', 'AI service request failed');
}
