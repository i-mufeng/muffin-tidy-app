interface Subscriber {
  resolve: (value: string) => void;
  reject: (error: unknown) => void;
  signal?: AbortSignal;
  abort: () => void;
}
interface Job {
  key: string;
  path: string;
  started: boolean;
  focused: number;
  subscribers: Set<Subscriber>;
}

/** A bounded queue with shared in-flight work and independent caller cancellation. */
export function createMediaQueue(run: (key: string) => Promise<string>, concurrency = 4, maxPending = 256) {
  if (!Number.isInteger(concurrency) || concurrency < 1 || !Number.isInteger(maxPending) || maxPending < 1) {
    throw new RangeError("Media queue bounds must be positive integers");
  }
  const jobs = new Map<string, Job>();
  const pending: Job[] = [];
  let running = 0;
  const cancelled = () => new DOMException("Media request cancelled", "AbortError");

  function settle(job: Job, value?: string, error?: unknown) {
    jobs.delete(job.key);
    for (const subscriber of job.subscribers) {
      subscriber.signal?.removeEventListener("abort", subscriber.abort);
      if (value === undefined) subscriber.reject(error);
      else subscriber.resolve(value);
    }
    job.subscribers.clear();
  }

  function drain() {
    while (running < concurrency && pending.length) {
      // Keep insertion order intact: when the last focused subscription
      // goes away, a shared grid job resumes its original FIFO position.
      const index = pending.findIndex(job => job.focused > 0);
      const job = index < 0 ? pending.shift()! : pending.splice(index, 1)[0];
      job.started = true;
      running++;
      void (async () => {
        try { settle(job, await run(job.path)); }
        catch (error) { settle(job, undefined, error); }
        finally { running--; drain(); }
      })();
    }
  }

  return (path: string, signal?: AbortSignal, revision?: string, priority: "normal" | "focus" = "normal"): Promise<string> => {
    const key = revision ? JSON.stringify([path, revision]) : path;
    if (signal?.aborted) return Promise.reject(cancelled());
    let job = jobs.get(key);
    if (!job) {
      // Drop the oldest normal request first. Grid churn must not evict focus.
      if (pending.length >= maxPending) {
        const index = pending.findIndex(job => job.focused === 0);
        if (index < 0 && priority === "normal") return Promise.reject(cancelled());
        settle(pending.splice(Math.max(0, index), 1)[0], undefined, cancelled());
      }
      job = { key, path, started: false, focused: 0, subscribers: new Set() };
      jobs.set(key, job);
      pending.push(job);
    }
    const target = job;
    const promise = new Promise<string>((resolve, reject) => {
      const subscriber: Subscriber = {
        resolve, reject, signal,
        abort: () => {
          signal?.removeEventListener("abort", subscriber.abort);
          target.subscribers.delete(subscriber);
          if (priority === "focus") target.focused--;
          reject(cancelled());
          if (!target.started && target.subscribers.size === 0) {
            pending.splice(pending.indexOf(target), 1);
            jobs.delete(key);
          }
        },
      };
      target.subscribers.add(subscriber);
      if (priority === "focus") target.focused++;
      signal?.addEventListener("abort", subscriber.abort, { once: true });
    });
    drain();
    return promise;
  };
}
