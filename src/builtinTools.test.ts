import { describe, expect, it } from 'vitest';

import { builtinTools } from './builtinTools';

describe('builtinTools', () => {
  it.each(['aria2', 'video-link', 'network', 'ai-chat', 'template'])('does not expose retired built-in tool %s', (id) => {
    expect(builtinTools.map((tool) => tool.id)).not.toContain(id);
  });

  it('exposes Image only through an installed application', () => {
    expect(builtinTools.map((tool) => tool.id)).not.toContain('image');
    expect(builtinTools.map((tool) => tool.id)).not.toContain('recording');
  });
});
