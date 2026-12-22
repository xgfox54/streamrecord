#!/usr/bin/env node
// Copies or downloads the speaker identification models into app/frontend/src-tauri/bundled-identify and verifies
// every file against tools/identify/manifest.json. Downloads go to the given work folder only; converted files are
// produced with yunet_dynamic.py and export_light_asd.py (see README.md).
import fs from 'node:fs';
import path from 'node:path';
import {createHash} from 'node:crypto';
import {fileURLToPath} from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '../..');
const manifest = JSON.parse(fs.readFileSync(path.join(here, 'manifest.json'), 'utf8'));
const target = path.join(root, 'app/frontend/src-tauri/bundled-identify');
const sha = file => createHash('sha256').update(fs.readFileSync(file)).digest('hex');
const [mode, folder] = process.argv.slice(2);
if (!['--from', '--download'].includes(mode) || !folder) {
  console.error('Usage: node tools/identify/prepare-models.mjs --from <folder> | --download <work-folder>');
  process.exit(2);
}
if (mode === '--download') {
  fs.mkdirSync(folder, {recursive: true});
  const downloads = [
    ['wespeaker_en_voxceleb_resnet34.onnx', manifest.models[0].source, manifest.models[0].sha256],
    ['face_detection_yunet_2023mar.onnx', manifest.models[1].source, manifest.models[1].sourceSha256],
    ['face_recognition_sface_2021dec.onnx', manifest.models[2].source, manifest.models[2].sha256],
    ['pretrain_AVA_CVPR.model', manifest.models[3].source, manifest.models[3].sourceSha256],
  ];
  for (const [name, url, digest] of downloads) {
    const file = path.join(folder, name);
    if (fs.existsSync(file) && sha(file) === digest) { console.log('ok', name); continue; }
    const response = await fetch(url, {signal: AbortSignal.timeout(600_000)});
    if (!response.ok) throw new Error(name + ': HTTP ' + response.status);
    const bytes = Buffer.from(await response.arrayBuffer());
    if (createHash('sha256').update(bytes).digest('hex') !== digest) throw new Error(name + ': SHA-256 mismatch');
    fs.writeFileSync(file, bytes);
    console.log('downloaded', name, bytes.length);
  }
  console.log('Convert YuNet and Light-ASD as described in tools/identify/README.md, then run --from.');
  process.exit(0);
}
fs.mkdirSync(path.join(target, 'licenses'), {recursive: true});
for (const model of manifest.models) {
  const source = path.join(folder, model.name);
  if (!fs.existsSync(source)) throw new Error('Missing ' + model.name);
  if (fs.statSync(source).size !== model.bytes || sha(source) !== model.sha256) throw new Error('SHA-256 or size mismatch: ' + model.name);
  const destination = path.join(target, model.name);
  if (!(fs.existsSync(destination) && sha(destination) === model.sha256)) fs.copyFileSync(source, destination);
  console.log('verified', model.name);
}
for (const name of fs.readdirSync(path.join(here, 'licenses'))) fs.copyFileSync(path.join(here, 'licenses', name), path.join(target, 'licenses', name));
fs.copyFileSync(path.join(here, 'manifest.json'), path.join(target, 'manifest.json'));
console.log('bundled-identify ready:', target);
