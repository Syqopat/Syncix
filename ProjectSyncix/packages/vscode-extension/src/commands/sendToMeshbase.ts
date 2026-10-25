import * as fs from 'fs';
import * as http from 'http';
import * as path from 'path';
import * as vscode from 'vscode';
import * as env from '../core/env';
import { coreProjectRoot, syncFolderPath } from '../core/project';

/** The Meshbase app's local bridge; it keeps the library sign-ins, so Syncix never holds one. */
const MESHBASE = 'http://127.0.0.1:8791';
const MESHBASE_HEADER = { 'X-Meshbase-Studio': '1' };

/**
 * "Send to Meshbase" on a folder or a file in the sync folder.
 *
 * The object is exported from the core as a Roblox model (.rbxmx), the same file
 * `syncix build <target>` writes, and handed to the Meshbase app, which uploads it to the
 * chosen library as the Studio plugin's "Send to the library" does.
 */
export async function sendToMeshbase(uri?: vscode.Uri) {
    const syncFolder = syncFolderPath();
    const target = uri && syncFolder ? targetFor(uri.fsPath, syncFolder) : undefined;
    if (!target) {
        vscode.window.showErrorMessage('Syncix: choose a folder or a file inside the sync folder to send.');
        return;
    }

    let status: any;
    try {
        status = JSON.parse((await request('GET', `${MESHBASE}/status`, MESHBASE_HEADER)).toString());
    } catch {
        vscode.window.showErrorMessage('Syncix: Meshbase is not running. Open the Meshbase app and sign in to a library.');
        return;
    }
    const libraries: { slot: number; title: string }[] = status.libraries ?? [];
    if (libraries.length === 0) {
        vscode.window.showErrorMessage('Syncix: no library is open in Meshbase. Sign in to one there first.');
        return;
    }
    const library =
        libraries.length === 1
            ? libraries[0]
            : (
                  await vscode.window.showQuickPick(
                      libraries.map((l) => ({ label: l.title || `Library ${l.slot}`, library: l })),
                      { title: 'Syncix: send to which library?' }
                  )
              )?.library;
    if (!library) return;

    const name = await vscode.window.showInputBox({
        title: 'Syncix: name in the library',
        value: target.name,
    });
    if (!name) return;
    const category = await vscode.window.showInputBox({
        title: 'Syncix: category (optional)',
        prompt: 'Tags the library files it under; leave empty for none',
    });
    if (category === undefined) return;

    await vscode.window.withProgress(
        { location: vscode.ProgressLocation.Notification, title: `Syncix: sending ${name} to Meshbase...` },
        async () => {
            try {
                const token = env.readTokenFile(coreProjectRoot());
                const model = await request(
                    'GET',
                    `${env.getBaseUrl()}/model/export?target=${encodeURIComponent(target.target)}`,
                    token ? { 'X-Syncix-Token': token } : {}
                );
                const query = new URLSearchParams({ slot: String(library.slot), name, category }).toString();
                const answer = JSON.parse(
                    (await request('POST', `${MESHBASE}/upload?${query}`, MESHBASE_HEADER, model)).toString()
                );
                if (answer.same) {
                    vscode.window.showInformationMessage(`Syncix: ${library.title} has ${name} already.`);
                } else if (answer.status === 'pending') {
                    vscode.window.showInformationMessage(`Syncix: ${name} waits for an admin's approval in ${library.title}.`);
                } else {
                    vscode.window.showInformationMessage(`Syncix: ${name} is in ${library.title}.`);
                }
            } catch (err: any) {
                vscode.window.showErrorMessage(`Syncix: not sent: ${err?.message ?? err}`);
            }
        }
    );
}

/**
 * The object a path in the sync folder stands for, as a target the core takes.
 *
 * A data file carries the object's identity, which survives any name; a folder's lives in
 * its init file. A script has none on disk, so its dot path is used.
 */
export function targetFor(fsPath: string, syncFolder: string): { target: string; name: string } | undefined {
    const rel = path.relative(syncFolder, fsPath);
    if (!rel || rel.startsWith('..') || path.isAbsolute(rel)) return undefined;

    let dataFile: string | undefined;
    let segments = rel.split(path.sep);
    if (fs.existsSync(fsPath) && fs.statSync(fsPath).isDirectory()) {
        dataFile = fs.readdirSync(fsPath).find((f) => /^init\.[^.]+\.json$/.test(f));
        dataFile = dataFile && path.join(fsPath, dataFile);
    } else {
        const file = segments.pop() as string;
        if (/^init\./.test(file)) {
            if (/\.json$/.test(file) && !/\.meta\.json$/.test(file)) dataFile = fsPath;
        } else {
            if (/\.json$/.test(file) && !/\.meta\.json$/.test(file)) dataFile = fsPath;
            segments.push(file.split('.')[0]);
        }
    }
    const names = segments.map((s) => s.replace(/_[0-9a-f]{8}$/, ''));
    const name = names[names.length - 1];
    if (!name) return undefined;

    if (dataFile) {
        try {
            const id = JSON.parse(fs.readFileSync(dataFile, 'utf8')).syncix_id;
            if (typeof id === 'string' && id.length > 0) return { target: id, name };
        } catch {
            // An unreadable file falls back to the path.
        }
    }
    return { target: names.join('.'), name };
}

function request(method: string, url: string, headers: Record<string, string>, body?: Buffer): Promise<Buffer> {
    return new Promise((resolve, reject) => {
        const req = http.request(
            url,
            { method, headers: body ? { ...headers, 'Content-Length': body.length } : headers },
            (res) => {
                const chunks: Buffer[] = [];
                res.on('data', (c) => chunks.push(c));
                res.on('end', () => {
                    const data = Buffer.concat(chunks);
                    if ((res.statusCode ?? 500) >= 400) {
                        let reason = `${res.statusCode}`;
                        try {
                            reason = JSON.parse(data.toString()).error ?? reason;
                        } catch {
                            reason = data.toString().trim() || reason;
                        }
                        reject(new Error(reason));
                    } else {
                        resolve(data);
                    }
                });
            }
        );
        req.on('error', reject);
        req.setTimeout(300_000, () => req.destroy(new Error('timed out')));
        if (body) req.write(body);
        req.end();
    });
}
