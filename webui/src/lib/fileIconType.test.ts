import assert from 'node:assert/strict';
import { test } from 'node:test';
import { classifyFileIcon } from './fileIconType.ts';

test('directories map to closed and open folder icons', () => {
  assert.equal(classifyFileIcon('src', true, false), 'folder');
  assert.equal(classifyFileIcon('src', true, true), 'folder_open');
  assert.equal(classifyFileIcon('C:\\repo\\crates', true, false), 'folder');
  assert.equal(classifyFileIcon('crates/jeikcode-config', true, true), 'folder_open');
});

test('common source and config extensions resolve accurately', () => {
  const cases: Array<[string, string]> = [
    ['lib.rs', 'rust'],
    ['endpoints.rs', 'rust'],
    ['app.ts', 'typescript'],
    ['types.mts', 'typescript'],
    ['index.cts', 'typescript'],
    ['global.d.ts', 'typescript'],
    ['module.d.mts', 'typescript'],
    ['legacy.d.cts', 'typescript'],
    ['PreviewPanel.tsx', 'react_ts'],
    ['main.js', 'javascript'],
    ['build.mjs', 'javascript'],
    ['config.cjs', 'javascript'],
    ['Widget.jsx', 'react'],
    ['SKILL.md', 'markdown'],
    ['README.MD', 'markdown'],
    ['guide.mdx', 'markdown'],
    ['package.json', 'json'],
    ['tsconfig.jsonc', 'json'],
    ['manifest.webmanifest', 'json'],
    ['Cargo.toml', 'toml'],
    ['ci.yaml', 'yaml'],
    ['ci.yml', 'yaml'],
    ['index.html', 'html'],
    ['app.css', 'css'],
    ['theme.scss', 'scss'],
    ['Main.java', 'java'],
    ['build.gradle', 'java'],
    ['App.kt', 'kotlin'],
    ['script.kts', 'kotlin'],
    ['tool.py', 'python'],
    ['notebook.ipynb', 'python'],
    ['main.go', 'go'],
    ['util.c', 'c'],
    ['util.h', 'c'],
    ['engine.cpp', 'cpp'],
    ['engine.hpp', 'cpp'],
    ['Program.cs', 'csharp'],
    ['App.swift', 'swift'],
    ['app.rb', 'ruby'],
    ['index.php', 'php'],
    ['App.vue', 'vue'],
    ['App.svelte', 'svelte'],
    ['deploy.sh', 'shell'],
    ['run.bash', 'shell'],
    ['run.cmd', 'shell'],
    ['setup.ps1', 'powershell'],
    ['schema.sql', 'sql'],
    ['app.db', 'sql'],
    ['schema.prisma', 'sql'],
    ['pom.xml', 'xml'],
    ['logo.svg', 'svg'],
    ['photo.PNG', 'image'],
    ['avatar.webp', 'image'],
    ['settings.ini', 'config'],
    ['infra.tf', 'config'],
    ['report.pdf', 'pdf'],
    ['data.csv', 'table'],
    ['sheet.xlsx', 'table'],
    ['bundle.tar.gz', 'archive'],
    ['release.zip', 'archive'],
    ['sound.mp3', 'audio'],
    ['clip.mp4', 'video'],
    ['notes.txt', 'text'],
    ['daemon.log', 'text'],
    ['unknown.xyz', 'file'],
  ];

  for (const [name, expected] of cases) {
    assert.equal(classifyFileIcon(name), expected, `expected ${name} -> ${expected}`);
  }
});

test('exact filenames, prefixes, and multi-segment suffixes take priority', () => {
  assert.equal(classifyFileIcon('Cargo.lock'), 'lock');
  assert.equal(classifyFileIcon('package-lock.json'), 'lock');
  assert.equal(classifyFileIcon('pnpm-lock.yaml'), 'lock');
  assert.equal(classifyFileIcon('go.sum'), 'lock');
  assert.equal(classifyFileIcon('Dockerfile'), 'docker');
  assert.equal(classifyFileIcon('Dockerfile.dev'), 'docker');
  assert.equal(classifyFileIcon('api.dockerfile'), 'docker');
  assert.equal(classifyFileIcon('docker-compose.yml'), 'docker');
  assert.equal(classifyFileIcon('docker-compose.prod.yaml'), 'docker');
  assert.equal(classifyFileIcon('compose.override.yml'), 'docker');
  assert.equal(classifyFileIcon('.gitignore'), 'git');
  assert.equal(classifyFileIcon('.gitconfig'), 'git');
  assert.equal(classifyFileIcon('.env'), 'env');
  assert.equal(classifyFileIcon('.env.local'), 'env');
  assert.equal(classifyFileIcon('Makefile'), 'config');
  assert.equal(classifyFileIcon('CMakeLists.txt'), 'config');
  assert.equal(classifyFileIcon('.editorconfig'), 'config');
  assert.equal(classifyFileIcon('.bashrc'), 'shell');
  assert.equal(classifyFileIcon('Gemfile'), 'ruby');
  assert.equal(classifyFileIcon('README'), 'markdown');
  assert.equal(classifyFileIcon('CHANGELOG'), 'markdown');
  assert.equal(classifyFileIcon('AGENTS'), 'markdown');
  assert.equal(classifyFileIcon('LICENSE'), 'text');
});

test('handles Windows/POSIX paths, case insensitivity, and edge cases safely', () => {
  assert.equal(classifyFileIcon('E:\\code\\jeikcode\\crates\\jeikcode-config\\src\\i18n\\endpoints.RS'), 'rust');
  assert.equal(classifyFileIcon('/home/user/repo/release-pipeline/SKILL.md'), 'markdown');
  assert.equal(classifyFileIcon('C:\\repo\\nested\\.env.production'), 'env');

  // 原型链键不能误命中内置属性
  assert.equal(classifyFileIcon('constructor'), 'file');
  assert.equal(classifyFileIcon('__proto__'), 'file');
  assert.equal(classifyFileIcon('toString'), 'file');
  assert.equal(classifyFileIcon('file.constructor'), 'file');
  assert.equal(classifyFileIcon('file.__proto__'), 'file');

  // 空值、无扩展名、末尾点与纯隐藏文件
  assert.equal(classifyFileIcon(''), 'file');
  assert.equal(classifyFileIcon('Makefile.unknown'), 'file');
  assert.equal(classifyFileIcon('trailing.'), 'file');
  assert.equal(classifyFileIcon('.hidden'), 'file');
});
