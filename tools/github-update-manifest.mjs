#!/usr/bin/env node
// Writes the GitHub update manifest (latest.json) for a release installer. Sign it afterwards with the update key:
//   npx tauri signer sign -f <stream-record-update.key> latest.json   (password through TAURI_SIGNING_PRIVATE_KEY_PASSWORD)
// Upload latest.json and latest.json.sig with the installer to the GitHub release that is marked latest.
// Usage: node tools/github-update-manifest.mjs <version> <installer.exe> <notes> <output folder>
import {createHash} from 'node:crypto';
import {createReadStream,statSync,writeFileSync} from 'node:fs';
import {basename,join} from 'node:path';

const [version,installer,notes,output]=process.argv.slice(2);
if(!/^\d+\.\d+\.\d+$/.test(version??'')||!installer||!notes||!output){console.error('Usage: node tools/github-update-manifest.mjs <version> <installer.exe> <notes> <output folder>');process.exit(2);}
const name=`Stream-Record-${version}-windows-x64-setup.exe`;
if(basename(installer)!==name){console.error(`The installer must be named ${name}`);process.exit(2);}
const hash=createHash('sha256');
for await(const chunk of createReadStream(installer))hash.update(chunk);
const manifest={
 version,
 notes,
 releaseUrl:`https://github.com/xgfox54/streamrecord/releases/tag/v${version}`,
 installer:{name,url:`https://github.com/xgfox54/streamrecord/releases/download/v${version}/${name}`,bytes:statSync(installer).size,sha256:hash.digest('hex')},
};
// The app verifies the exact bytes, so the file is written once without a trailing newline.
writeFileSync(join(output,'latest.json'),JSON.stringify(manifest));
console.log(JSON.stringify(manifest,null,1));

