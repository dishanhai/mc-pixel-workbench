import type { PixelEdit, Snapshot } from "./api.ts";

export function candidatePreview(doc: Snapshot, edits: PixelEdit[]): Snapshot {
  const rgba = doc.rgba.slice();
  for (const edit of edits) {
    if (edit.x < 0 || edit.x >= doc.width || edit.y < 0 || edit.y >= doc.height) continue;
    const offset = (edit.y * doc.width + edit.x) * 4;
    for (let channel = 0; channel < 4; channel++) rgba[offset + channel] = edit.rgba[channel];
  }
  return { ...doc, rgba, writable: false, alphaWritable: false, canUndo: false, canRedo: false };
}

export function stepForEdit(doc: Snapshot, edit: PixelEdit) {
  const animation = doc.animation;
  if (!animation) return -1;
  const columns = Math.floor(doc.width / animation.frameWidth);
  const sourceFrame = Math.floor(edit.y / animation.frameHeight) * columns + Math.floor(edit.x / animation.frameWidth);
  return animation.frames.findIndex(frame => frame.index === sourceFrame);
}
