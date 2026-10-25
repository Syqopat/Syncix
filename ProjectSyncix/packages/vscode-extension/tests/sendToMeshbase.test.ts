import { afterAll, describe, expect, it } from 'vitest';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import { targetFor } from '../src/commands/sendToMeshbase';

const sync = fs.mkdtempSync(path.join(os.tmpdir(), 'syncix-send-'));
const write = (rel: string, text: string) => {
    fs.mkdirSync(path.dirname(path.join(sync, rel)), { recursive: true });
    fs.writeFileSync(path.join(sync, rel), text);
};
write('Workspace/Tree/init.model.json', JSON.stringify({ syncix_id: 'tree-id' }));
write('Workspace/Door_1a2b3c4d.part.json', JSON.stringify({ syncix_id: 'door-id' }));
write('ServerScriptService/Main.server.lua', 'print(1)');
write('ServerScriptService/Main.meta.json', '{}');
afterAll(() => fs.rmSync(sync, { recursive: true, force: true }));

describe('targetFor', () => {
    it('takes the identity a data file or a folder carries', () => {
        expect(targetFor(path.join(sync, 'Workspace/Tree'), sync)).toEqual({ target: 'tree-id', name: 'Tree' });
        expect(targetFor(path.join(sync, 'Workspace/Tree/init.model.json'), sync)).toEqual({ target: 'tree-id', name: 'Tree' });
        expect(targetFor(path.join(sync, 'Workspace/Door_1a2b3c4d.part.json'), sync)).toEqual({ target: 'door-id', name: 'Door' });
    });

    it('falls back to the dot path for a script', () => {
        expect(targetFor(path.join(sync, 'ServerScriptService/Main.server.lua'), sync)).toEqual({
            target: 'ServerScriptService.Main',
            name: 'Main',
        });
    });

    it('refuses what is outside the sync folder', () => {
        expect(targetFor(os.tmpdir(), sync)).toBeUndefined();
        expect(targetFor(sync, sync)).toBeUndefined();
    });
});
