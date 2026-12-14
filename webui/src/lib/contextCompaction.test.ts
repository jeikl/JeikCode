import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  effectivePrecompactLeadTokens,
  inputWatermarkBudget,
  minPrecompactRunwayTokens,
  normalizeImageCleanScope,
  normalizeImageCompressionMode,
  normalizeMaxHistoryImageMb,
  normalizeMaxHistoryImages,
  normalizeMaxSingleRequestImages,
  normalizePrecompactLeadTokens,
  precomputeWindowEligible,
} from './contextCompaction.ts';

test('normalizePrecompactLeadTokens treats 0 as Auto and clamps positive overrides', () => {
  assert.equal(normalizePrecompactLeadTokens(0), 0);
  assert.equal(normalizePrecompactLeadTokens(-100), 0);
  assert.equal(normalizePrecompactLeadTokens(1), 5_000);
  assert.equal(normalizePrecompactLeadTokens(45_000), 45_000);
  assert.equal(normalizePrecompactLeadTokens(300_000), 200_000);
  assert.equal(normalizePrecompactLeadTokens(undefined, 0), 0);
});

test('effectivePrecompactLeadTokens auto curve matches approved table across all windows', () => {
  const expected: Array<[number, number]> = [
    [32_000, 10_000],
    [64_000, 21_000],
    [100_000, 30_000],
    [128_000, 33_000],
    [200_000, 39_000],
    [256_000, 42_000],
    [320_000, 46_000],
    [400_000, 48_000],
    [500_000, 48_000],
    [1_000_000, 48_000],
    [2_000_000, 48_000],
  ];
  for (const [windowTokens, lead] of expected) {
    const { budget } = inputWatermarkBudget(windowTokens);
    assert.equal(
      effectivePrecompactLeadTokens(0, budget, 0.88),
      lead,
      `window ${windowTokens} effective budget ${budget}`,
    );
  }
});

test('effectivePrecompactLeadTokens enforces half-watermark cap on low custom watermarks', () => {
  const w64 = inputWatermarkBudget(64_000).budget;
  assert.equal(effectivePrecompactLeadTokens(0, w64, 0.5), 12_000);

  const w128 = inputWatermarkBudget(128_000).budget;
  assert.equal(effectivePrecompactLeadTokens(0, w128, 0.5), 27_000);

  // Manual override bypasses auto formula
  assert.equal(effectivePrecompactLeadTokens(45_000, w128, 0.88), 45_000);
});

test('precomputeWindowEligible unlocks 64K under Auto mode while catching 45K manual fallback', () => {
  const w64 = inputWatermarkBudget(64_000).budget;
  assert.equal(minPrecompactRunwayTokens(w64), 7_200);
  assert.equal(precomputeWindowEligible(w64, 0.88, 0), true);
  assert.equal(precomputeWindowEligible(w64, 0.88, 45_000), false);
});

test('multimodal compaction normalizers enforce sentinel and clamped positive bounds', () => {
  assert.equal(normalizeImageCleanScope('all'), 'all');
  assert.equal(normalizeImageCleanScope('synthetic_only'), 'synthetic_only');
  assert.equal(normalizeImageCleanScope('unexpected'), 'synthetic_only');

  assert.equal(normalizeImageCompressionMode('auto'), 'auto');
  assert.equal(normalizeImageCompressionMode('none'), 'none');
  assert.equal(normalizeImageCompressionMode('unexpected'), 'auto');

  assert.equal(normalizeMaxSingleRequestImages(undefined), 10);
  assert.equal(normalizeMaxSingleRequestImages(0), 10);
  assert.equal(normalizeMaxSingleRequestImages(20), 20);
  assert.equal(normalizeMaxSingleRequestImages(999), 100);

  assert.equal(normalizeMaxHistoryImages(undefined), 0);
  assert.equal(normalizeMaxHistoryImages(0), 0);
  assert.equal(normalizeMaxHistoryImages(20), 20);
  assert.equal(normalizeMaxHistoryImages(999), 500);

  assert.equal(normalizeMaxHistoryImageMb(undefined), 32);
  assert.equal(normalizeMaxHistoryImageMb(0), 0);
  assert.equal(normalizeMaxHistoryImageMb(1024), 512);
  assert.equal(normalizeMaxHistoryImageMb(48), 48);
});
