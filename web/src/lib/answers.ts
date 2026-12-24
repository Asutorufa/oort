/**
 * What was asked for by key: each thing is asked once, and an answer that has arrived can be had
 * while rendering, so nothing is drawn without it first.
 */
export class Answers<T> {
  private asked = new Map<string, Promise<T>>();
  private arrived = new Map<string, T>();

  /** The answer, if it is here. */
  get(key: string): T | undefined {
    return this.arrived.get(key);
  }

  /** Whether asking for it takes no new request. */
  has(key: string): boolean {
    return this.asked.has(key);
  }

  /** A failure is not kept: the next one to ask tries again. */
  ask(key: string, load: () => Promise<T>): Promise<T> {
    const known = this.asked.get(key);
    if (known) return known;
    const answer = load();
    this.asked.set(key, answer);
    // Not if it was forgotten while on its way.
    const current = () => this.asked.get(key) === answer;
    answer.then(
      (value) => {
        if (current()) this.arrived.set(key, value);
      },
      () => {
        if (current()) this.asked.delete(key);
      },
    );
    return answer;
  }

  forget() {
    this.asked.clear();
    this.arrived.clear();
  }
}
