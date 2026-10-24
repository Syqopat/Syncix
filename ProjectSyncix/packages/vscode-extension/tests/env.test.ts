import { afterEach, describe, expect, it } from 'vitest';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import { robloxPluginsDir } from '../src/core/env';

const saved = { ...process.env };
afterEach(() => {
    process.env = { ...saved };
});

describe.runIf(process.platform === 'linux')('robloxPluginsDir on Linux', () => {
    it('finds the Plugins folder inside the Flatpak Vinegar prefix', () => {
        const home = fs.mkdtempSync(path.join(os.tmpdir(), 'syncix-home-'));
        const users = path.join(home, '.var/app/org.vinegarhq.Vinegar/data/vinegar/prefixes/studio/drive_c/users');
        fs.mkdirSync(path.join(users, 'Public'), { recursive: true });
        fs.mkdirSync(path.join(users, 'player', 'AppData'), { recursive: true });
        process.env.HOME = home;
        process.env.USER = 'someone-else';
        delete process.env.XDG_DATA_HOME;

        expect(robloxPluginsDir()).toBe(path.join(users, 'player', 'AppData', 'Local', 'Roblox', 'Plugins'));
        fs.rmSync(home, { recursive: true, force: true });
    });

    it('returns nothing when Vinegar is not installed', () => {
        const home = fs.mkdtempSync(path.join(os.tmpdir(), 'syncix-home-'));
        process.env.HOME = home;
        process.env.XDG_DATA_HOME = path.join(home, 'data');

        expect(robloxPluginsDir()).toBeUndefined();
        fs.rmSync(home, { recursive: true, force: true });
    });
});
