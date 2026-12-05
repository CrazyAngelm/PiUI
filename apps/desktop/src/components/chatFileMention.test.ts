import { describe, expect, it } from 'vitest';
import { chatFileMention } from './chatFileMention';

describe('chat file mentions in Markdown destinations', () => {
  it('offers a bare name or a project-relative path, normalised, and decodes what a link encodes', () => {
    expect(chatFileMention('report.xlsx')).toBe('report.xlsx');
    expect(chatFileMention('./out/report.xlsx')).toBe('out/report.xlsx');
    expect(chatFileMention('out\\img\\photo.png')).toBe('out/img/photo.png');
    expect(chatFileMention('out/%D0%BE%D1%82%D1%87%D1%91%D1%82%20final.xlsx')).toBe('out/отчёт final.xlsx');
    expect(chatFileMention('100%.xlsx')).toBe('100%.xlsx');
    expect(chatFileMention('out/report%23part%3F.xlsx')).toBe('out/report#part?.xlsx');
    const unicodePath = `${'я/'.repeat(100)}photo.png`;
    expect(chatFileMention(encodeURI(unicodePath))).toBe(unicodePath);
  });

  it('never forwards a destination that names a place of its own', () => {
    for (const href of [
      '',
      '   ',
      '#summary',
      '?download',
      'out/report.xlsx#summary',
      'out/report.xlsx?download',
      'C:\\Users\\test-user\\report.xlsx',
      'c:/Users/test-user/report.xlsx',
      'file:///C:/Users/test-user/report.xlsx',
      'sandbox:/mnt/data/report.xlsx',
      'javascript:alert(1)',
      'data:text/html,x',
      '/etc/passwd',
      '//server/share/report.xlsx',
      '\\\\server\\share\\report.xlsx',
      '../secret.png',
      'out/../../secret.png',
      'out/%2e%2e/%2e%2e/secret.png',
      'a\u0000b.png',
      '.',
      './',
      `${'a/'.repeat(300)}b.png`,
      `${'я/'.repeat(172)}b.png`,
    ]) expect(chatFileMention(href), JSON.stringify(href)).toBeUndefined();
  });
});
