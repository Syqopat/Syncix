import { describe, expect, it } from 'vitest';

import { uploadsToRoblox } from '../src/commands/importIntoStudio';

describe('uploadsToRoblox', () => {
    it('is true for media and false for what is read on this machine', () => {
        expect(uploadsToRoblox('/a/Logo.PNG')).toBe(true);
        expect(uploadsToRoblox('/a/theme.mp3')).toBe(true);
        expect(uploadsToRoblox('/a/snail.glb')).toBe(true);
        expect(uploadsToRoblox('/a/Tower.rbxm')).toBe(false);
        expect(uploadsToRoblox('/a/Door.server.lua')).toBe(false);
        expect(uploadsToRoblox('/a/model')).toBe(false);
    });
});
