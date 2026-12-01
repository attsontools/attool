import { describe, expect, it } from 'vitest';

import {
  pluginFrameFailureMessage,
  preparePluginFrameSession,
  validatePluginFrameFailure,
  type PluginFrameSession
} from './pluginFrameSession';

describe('frame preparation lifecycle', () => {
  it('revokes a resource session if its creation finishes after disposal', async () => {
    let finishCreation!: (session: PluginFrameSession) => void;
    let creationStarted!: () => void;
    const started = new Promise<void>((resolve) => { creationStarted = resolve; });
    const creation = new Promise<PluginFrameSession>((resolve) => {
      finishCreation = resolve;
    });
    let current = true;
    const revoked: string[] = [];
    const pending = preparePluginFrameSession({
      prepare: async () => {},
      isCurrent: () => current,
      create: () => { creationStarted(); return creation; },
      revoke: async (session) => { revoked.push(session.sessionId); }
    });
    await started;
    current = false;
    finishCreation({ sessionId: 'stale', launchToken: 'stale', url: 'stale' });
    expect(await pending).toBeNull();
    expect(revoked).toEqual(['stale']);
  });

  it.each(['disposed', 'replaced'])('does not create a frame after preparation becomes %s', async (reason) => {
    let finishPreparation!: () => void;
    const preparation = new Promise<void>((resolve) => { finishPreparation = resolve; });
    let disposed = false;
    let revision = 1;
    let creations = 0;
    const pending = preparePluginFrameSession({
      prepare: () => preparation,
      isCurrent: () => !disposed && revision === 1,
      create: async () => {
        creations++;
        return { sessionId: 'stale', launchToken: 'stale', url: 'stale' };
      },
      revoke: async () => {}
    });
    if (reason === 'disposed') disposed = true;
    else revision++;
    finishPreparation();
    expect(await pending).toBeNull();
    expect(creations).toBe(0);
  });
});

describe('plugin frame failure messages', () => {
  const source = {};
  const context = {
    source,
    launchToken: 'current-token',
    revision: 4,
    currentRevision: 4,
    launchPending: true
  };

  it('accepts a fixed failure category from the current frame and launch', () => {
    expect(validatePluginFrameFailure({
      source,
      data: {
        type: 'attool:frame-error',
        launchToken: 'current-token',
        category: 'preload'
      }
    }, context)).toBe('preload');
  });

  it('rejects messages from another frame, launch, or loading revision', () => {
    expect(validatePluginFrameFailure({
      source: {},
      data: {
        type: 'attool:frame-error',
        launchToken: 'current-token',
        category: 'resource'
      }
    }, context)).toBeNull();
    expect(validatePluginFrameFailure({
      source,
      data: {
        type: 'attool:frame-error',
        launchToken: 'old-token',
        category: 'resource'
      }
    }, context)).toBeNull();
    expect(validatePluginFrameFailure({
      source,
      data: {
        type: 'attool:frame-error',
        launchToken: 'current-token',
        category: 'resource'
      }
    }, { ...context, currentRevision: 5 })).toBeNull();
  });

  it('ignores runtime errors after the launch has completed', () => {
    expect(validatePluginFrameFailure({
      source,
      data: {
        type: 'attool:frame-error',
        launchToken: 'current-token',
        category: 'runtime'
      }
    }, { ...context, launchPending: false })).toBeNull();
  });

  it('rejects plugin-controlled message text and unknown categories', () => {
    expect(validatePluginFrameFailure({
      source,
      data: {
        type: 'attool:frame-error',
        launchToken: 'current-token',
        category: '<img src=x onerror=alert(1)>',
        message: '/home/user/private/plugin.js'
      }
    }, context)).toBeNull();
  });

  it('maps categories to stable host-owned user messages', () => {
    expect(pluginFrameFailureMessage('resource')).toBe('应用资源加载失败');
    expect(pluginFrameFailureMessage('preload')).toBe('应用模块加载失败');
    expect(pluginFrameFailureMessage('runtime')).toBe('应用启动脚本执行失败');
  });
});
