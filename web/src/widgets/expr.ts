/**
 * The expression language of reactive widgets: arithmetic, comparisons, conditionals and a few
 * math functions. Expressions come from the model, so they are parsed and walked here — never
 * `eval` / `Function`, no property access, and only own keys of the variables are visible.
 */

export type Value = number | string | boolean;
export type Vars = Record<string, unknown>;

type Node =
  | { t: "lit"; v: Value }
  | { t: "var"; name: string }
  | { t: "unary"; op: "-" | "+" | "!"; a: Node }
  | { t: "binary"; op: string; a: Node; b: Node }
  | { t: "cond"; c: Node; a: Node; b: Node }
  | { t: "call"; name: string; args: Node[] };

const MAX_LENGTH = 600;
const MAX_DEPTH = 40;

const FUNCTIONS: Record<string, (...a: number[]) => number> = {
  abs: Math.abs,
  min: Math.min,
  max: Math.max,
  floor: Math.floor,
  ceil: Math.ceil,
  sqrt: Math.sqrt,
  pow: Math.pow,
  exp: Math.exp,
  log: Math.log,
  ln: Math.log,
  log10: Math.log10,
  log2: Math.log2,
  sin: Math.sin,
  cos: Math.cos,
  tan: Math.tan,
  sum: (...a) => a.reduce((s, x) => s + x, 0),
  round: (x, digits = 0) => {
    const f = 10 ** digits;
    return Math.round(x * f) / f;
  },
  clamp: (x, lo, hi) => Math.min(Math.max(x, lo), hi),
};

const TOKEN = /\s*(?:(\d+(?:\.\d*)?(?:[eE][+-]?\d+)?|\.\d+(?:[eE][+-]?\d+)?)|([\p{L}_$][\p{L}\p{N}_]*)|("(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*')|(\*\*|==|!=|<=|>=|&&|\|\||[-+*/%^<>!?:(),]))/uy;

interface Token {
  kind: "num" | "id" | "str" | "op";
  text: string;
}

function tokenize(src: string): Token[] {
  const out: Token[] = [];
  let at = 0;
  const end = src.trimEnd().length;
  while (at < end) {
    TOKEN.lastIndex = at;
    const m = TOKEN.exec(src);
    if (!m) throw new Error(`unexpected character at ${at}`);
    if (m[1] !== undefined) out.push({ kind: "num", text: m[1] });
    else if (m[2] !== undefined) out.push({ kind: "id", text: m[2] });
    else if (m[3] !== undefined) out.push({ kind: "str", text: m[3].slice(1, -1).replace(/\\(.)/g, "$1") });
    else out.push({ kind: "op", text: m[4] === "**" ? "^" : m[4] });
    at = TOKEN.lastIndex;
  }
  return out;
}

/** Binary operators by binding strength, weakest first. `^` is handled by `power`. */
const LEVELS = [["||"], ["&&"], ["==", "!="], ["<", "<=", ">", ">="], ["+", "-"], ["*", "/", "%"]];

function parse(src: string): Node {
  if (src.length > MAX_LENGTH) throw new Error("expression too long");
  const tokens = tokenize(src);
  let i = 0;
  let depth = 0;
  const peek = () => (tokens[i]?.kind === "op" ? tokens[i].text : "");
  const eat = (op: string) => {
    if (peek() !== op) throw new Error(`expected ${op}`);
    i++;
  };
  const nested = (f: () => Node): Node => {
    if (++depth > MAX_DEPTH) throw new Error("expression too deep");
    const n = f();
    depth--;
    return n;
  };

  const expression = (): Node =>
    nested(() => {
      const c = binary(0);
      if (peek() !== "?") return c;
      i++;
      const a = expression();
      eat(":");
      return { t: "cond", c, a, b: expression() };
    });
  const binary = (level: number): Node => {
    if (level === LEVELS.length) return unary();
    let a = binary(level + 1);
    while (LEVELS[level].includes(peek())) {
      const op = tokens[i++].text;
      a = { t: "binary", op, a, b: binary(level + 1) };
    }
    return a;
  };
  const unary = (): Node => {
    const op = peek();
    if (op === "-" || op === "+" || op === "!") {
      i++;
      return nested(() => ({ t: "unary", op, a: unary() }));
    }
    return power();
  };
  // Right associative, and binds tighter than a leading minus: -2^2 is -4.
  const power = (): Node => {
    const a = primary();
    if (peek() !== "^") return a;
    i++;
    return nested(() => ({ t: "binary", op: "^", a, b: unary() }));
  };
  const primary = (): Node => {
    const token = tokens[i++];
    if (!token) throw new Error("unexpected end");
    if (token.kind === "num") return { t: "lit", v: Number(token.text) };
    if (token.kind === "str") return { t: "lit", v: token.text };
    if (token.kind === "id") {
      if (token.text === "true" || token.text === "false") return { t: "lit", v: token.text === "true" };
      if (peek() !== "(") return { t: "var", name: token.text };
      i++;
      const args: Node[] = [];
      while (peek() !== ")") {
        args.push(expression());
        if (peek() !== ")") eat(",");
      }
      i++;
      return { t: "call", name: token.text, args };
    }
    if (token.text !== "(") throw new Error(`unexpected ${token.text}`);
    const inner = expression();
    eat(")");
    return inner;
  };

  const root = expression();
  if (i !== tokens.length) throw new Error("unexpected trailing input");
  return root;
}

/** Form inputs hold strings: a numeric string counts as its number. */
function num(v: Value): number {
  if (typeof v === "string" && !v.trim()) return NaN;
  return Number(v);
}

function run(n: Node, vars: Vars): Value {
  switch (n.t) {
    case "lit":
      return n.v;
    case "var": {
      const v = Object.hasOwn(vars, n.name) ? vars[n.name] : undefined;
      if (typeof v === "number" || typeof v === "boolean" || typeof v === "string") return v;
      // `Math.PI` is the one constant worth having.
      if (n.name === "PI" || n.name === "pi") return Math.PI;
      throw new Error(`unknown variable ${n.name}`);
    }
    case "unary": {
      const a = run(n.a, vars);
      if (n.op === "!") return !a;
      return n.op === "-" ? -num(a) : num(a);
    }
    case "cond":
      return run(n.c, vars) ? run(n.a, vars) : run(n.b, vars);
    case "call": {
      if (n.name === "if" && n.args.length === 3) return run(n.args[0], vars) ? run(n.args[1], vars) : run(n.args[2], vars);
      if (!Object.hasOwn(FUNCTIONS, n.name)) throw new Error(`unknown function ${n.name}`);
      return FUNCTIONS[n.name](...n.args.map((a) => num(run(a, vars))));
    }
    case "binary": {
      if (n.op === "&&") return !!run(n.a, vars) && !!run(n.b, vars);
      if (n.op === "||") return !!run(n.a, vars) || !!run(n.b, vars);
      const a = run(n.a, vars);
      const b = run(n.b, vars);
      switch (n.op) {
        case "==":
          return typeof a === typeof b ? a === b : num(a) === num(b);
        case "!=":
          return typeof a === typeof b ? a !== b : num(a) !== num(b);
        case "+": {
          if (!Number.isNaN(num(a)) && !Number.isNaN(num(b))) return num(a) + num(b);
          const text = String(a) + String(b);
          if (text.length > MAX_LENGTH) throw new Error("text too long");
          return text;
        }
        case "-":
          return num(a) - num(b);
        case "*":
          return num(a) * num(b);
        case "/":
          return num(a) / num(b);
        case "%":
          return num(a) % num(b);
        case "^":
          return num(a) ** num(b);
        case "<":
          return num(a) < num(b);
        case "<=":
          return num(a) <= num(b);
        case ">":
          return num(a) > num(b);
        default:
          return num(a) >= num(b);
      }
    }
  }
}

const cache = new Map<string, Node | null>();

function compile(src: string): Node | null {
  let node = cache.get(src);
  if (node === undefined) {
    try {
      node = parse(src);
    } catch {
      node = null;
    }
    // Partial expressions pile up while a widget streams in.
    if (cache.size > 500) cache.clear();
    cache.set(src, node);
  }
  return node;
}

/** The value of `src`, or `undefined` when it cannot be computed (never throws). */
export function evaluate(src: unknown, vars: Vars): Value | undefined {
  if (typeof src === "number") return Number.isFinite(src) ? src : undefined;
  if (typeof src !== "string") return undefined;
  const node = compile(src);
  if (!node) return undefined;
  try {
    const v = run(node, vars);
    return typeof v === "number" && !Number.isFinite(v) ? undefined : v;
  } catch {
    return undefined;
  }
}

export function evaluateNumber(src: unknown, vars: Vars): number | undefined {
  const v = evaluate(src, vars);
  if (v === undefined) return undefined;
  const n = num(v);
  return Number.isFinite(n) ? n : undefined;
}

export const MAX_SERIES_POINTS = 200;

/** `{x, y}` points of `expr` for `x` in `[from, to]`. */
export function sampleSeries(expr: string, range: { from?: unknown; to?: unknown; step?: unknown }, vars: Vars): { x: number; y: number }[] {
  const from = evaluateNumber(range.from, vars);
  const to = evaluateNumber(range.to, vars);
  if (from === undefined || to === undefined || to < from) return [];
  let step = evaluateNumber(range.step ?? 1, vars) ?? 1;
  if (step <= 0) step = 1;
  step = Math.max(step, (to - from) / MAX_SERIES_POINTS);
  const out: { x: number; y: number }[] = [];
  // Counting instead of adding keeps 0.1 steps from drifting.
  const count = Math.floor((to - from) / step + 1e-9);
  for (let i = 0; i <= count; i++) {
    const x = Number((from + i * step).toPrecision(12));
    const y = evaluateNumber(expr, { ...vars, x });
    if (y !== undefined) out.push({ x, y });
  }
  return out;
}
