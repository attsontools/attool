import { describe, expect, it } from 'vitest';

import { applicationDisplayName } from './applicationDisplayName';

describe('applicationDisplayName', () => {
  it('localizes the published official Image name without changing its signed metadata', () => {
    const app = { appId: 'com.attson.image', publisherId: 'com.attson', name: 'AT.Image' };

    expect(applicationDisplayName(app)).toBe('图片工具');
    expect(app.name).toBe('AT.Image');
  });

  it.each([
    { appId: 'com.example.image', publisherId: 'com.attson', name: 'AT.Image' },
    { appId: 'com.attson.image', publisherId: 'com.example', name: 'AT.Image' },
    { appId: 'com.attson.image', publisherId: 'com.attson', name: '图片工具' },
    { appId: 'com.attson.image', publisherId: 'com.attson', name: '图片工作室' }
  ])('preserves other identities and explicit names: $name', (app) => {
    expect(applicationDisplayName(app)).toBe(app.name);
  });
});
