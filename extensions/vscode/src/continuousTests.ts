export function continuousTests(run: (paths: ReadonlySet<string>) => Promise<void>, delay: number) {
  let pending = new Set<string>();
  let active: Promise<void> | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let stopped = false;

  function flush(): void {
    if (active || stopped) return;
    const paths = pending;
    pending = new Set();
    active = run(paths).finally(() => {
      active = undefined;
      if (pending.size && timer === undefined) schedule();
    });
  }

  function schedule(): void {
    if (timer !== undefined) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = undefined;
      flush();
    }, delay);
  }

  return {
    start: flush,
    changed(path: string) {
      if (stopped) return;
      pending.add(path);
      schedule();
    },
    async stop() {
      stopped = true;
      pending.clear();
      if (timer !== undefined) clearTimeout(timer);
      await active;
    },
  };
}
