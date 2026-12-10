// All coordinates refer to actual source PNG pixels, never the scaled preview.
export type Pattern = "wall" | "outer" | "inner";
type Sheet = { assetId: string; revision: number; width: number; height: number; rgba: number[] };
type Quad = { source: "base" | "atlas"; x: number; y: number };
export type Connected = {
  format: "ldlib.connection"; pattern: Pattern; base: Sheet; atlas: Sheet; tileSize: number;
  cells: ([Quad, Quad, Quad, Quad] | null)[];
};
export type Seam = { cell: number; axis: "right" | "down" };

export function sourcePixel(view: Connected, cell: number, x: number, y: number) {
  const size = view.tileSize, half = size / 2, quads = view.cells[cell];
  if (!quads || !Number.isInteger(x) || !Number.isInteger(y) || x < 0 || y < 0 || x >= size || y >= size) return null;
  const q = quads[(y >= half ? 2 : 0) + (x >= half ? 1 : 0)];
  return { sheet: view[q.source], x: q.x + x % half, y: q.y + y % half };
}

export function seams(view: Connected): Seam[] {
  const result: Seam[] = [];
  for (let i = 0; i < 9; i++) if (view.cells[i]) {
    if (i % 3 < 2 && view.cells[i + 1]) result.push({ cell: i, axis: "right" });
    if (i < 6 && view.cells[i + 3]) result.push({ cell: i, axis: "down" });
  }
  return result;
}

export function readSeam(v: Connected, seam: Seam, offset: number) {
  const n = v.tileSize, i = seam.cell;
  const pair = seam.axis === "right"
    ? [sourcePixel(v, i, n-1, offset), sourcePixel(v, i+1, 0, offset)]
    : [sourcePixel(v, i, offset, n-1), sourcePixel(v, i+3, offset, 0)];
  return pair.map(p => {
    if (!p) return null;
    const k = 4 * (p.y*p.sheet.width+p.x);
    return { assetId: p.sheet.assetId, x: p.x, y: p.y, rgba: p.sheet.rgba.slice(k,k+4) };
  });
}

export function hitSeam(v: Connected, edges: Seam[], x: number, y: number) {
  if (x < 0 || y < 0 || x >= v.tileSize*3 || y >= v.tileSize*3) return null;
  let nearest: {index:number; offset:number} | null = null, best = v.tileSize / 4;
  for (let index=0; index<edges.length;index++) {
    const { cell, axis } = edges[index], n=v.tileSize;
    const dx=x-(cell%3)*n, dy=y-Math.floor(cell/3)*n;
    const off=axis==="right"?dy:dx, distance=Math.abs((axis==="right"?dx:dy)-n);
    if (off>=0 && off<n && distance<=best) { nearest={index,offset:Math.floor(off)}; best=distance; }
  }
  return nearest;
}
