export interface Subscription {
  unsubscribe: () => void
}

// The subset of an RxJS Subject that Tabby's web polyfills call.
export class Emitter<T> {
  private readonly subs = new Set<(value: T) => void>()
  private done = false

  get closed (): boolean {
    return this.done
  }

  subscribe (fn: (value: T) => void): Subscription {
    if (!this.done) {
      this.subs.add(fn)
    }
    return { unsubscribe: () => { this.subs.delete(fn) } }
  }

  next (value: T): void {
    if (this.done) {
      return
    }
    for (const fn of [...this.subs]) {
      fn(value)
    }
  }

  complete (): void {
    this.done = true
    this.subs.clear()
  }
}
