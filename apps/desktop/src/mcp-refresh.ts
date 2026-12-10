/** Coalesces event invalidations without polling, even across workspace switches. */
export function createMcpRefresh<T>(
  read: () => Promise<T>,
  accept: (state: T) => void,
  fail: (error: unknown) => void,
) {
  let generation = 0;
  let visible = false;
  let dirty = false;
  let pending = false;
  let disposed = false;

  async function drain() {
    if (disposed || !visible || !dirty || pending) return;
    dirty = false;
    pending = true;
    const started = generation;
    try {
      const result = await read();
      if (!disposed && visible && started === generation) accept(result);
    } catch (error) {
      if (!disposed && visible && started === generation) fail(error);
    } finally {
      pending = false;
      void drain();
    }
  }

  return {
    invalidate() { dirty = true; void drain(); },
    setVisible(next: boolean) {
      if (visible === next) return;
      visible = next;
      generation++;
      dirty = true;
      void drain();
    },
    reset(refresh = true) {
      generation++;
      dirty = refresh;
      void drain();
    },
    dispose() { disposed = true; },
  };
}
