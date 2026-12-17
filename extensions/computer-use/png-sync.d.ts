// pngjs 7's synchronous entry point accepts plain RGBA buffers. Importing
// the top-level PNG class also pulls both stream implementations into Bun.
declare module "pngjs/lib/png-sync.js" {
  interface Bitmap { width: number; height: number; data: Buffer }
  export function read(source: Buffer): Bitmap;
  export function write(image: Bitmap): Buffer;
}
