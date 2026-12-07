interface Parsed {
  core: [number, number, number]
  pre: string[]
}

function parse (version: string): Parsed | null {
  const m = /^\s*[=v]*\s*(\d+)\.(\d+)\.(\d+)(?:-?([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?\s*$/.exec(version)
  if (!m) {
    return null
  }
  return {
    core: [Number(m[1]), Number(m[2]), Number(m[3])],
    pre: m[4] ? m[4].split('.') : [],
  }
}

function compareIdentifiers (a: string, b: string): number {
  const an = /^\d+$/.test(a)
  const bn = /^\d+$/.test(b)
  if (an && bn) {
    return Math.sign(Number(a) - Number(b))
  }
  if (an !== bn) {
    return an ? -1 : 1
  }
  return a < b ? -1 : a > b ? 1 : 0
}

// semver's `compareLoose` for the version strings `/api/1/versions` returns; unparseable ones sort last.
export function compareVersions (a: string, b: string): number {
  const pa = parse(a)
  const pb = parse(b)
  if (!pa || !pb) {
    return pa ? 1 : pb ? -1 : 0
  }
  for (let i = 0; i < 3; i++) {
    const d = Math.sign(pa.core[i]! - pb.core[i]!)
    if (d) {
      return d
    }
  }
  if (!pa.pre.length || !pb.pre.length) {
    return pa.pre.length ? -1 : pb.pre.length ? 1 : 0
  }
  for (let i = 0; i < Math.max(pa.pre.length, pb.pre.length); i++) {
    const x = pa.pre[i]
    const y = pb.pre[i]
    if (x === undefined || y === undefined) {
      return x === undefined ? -1 : 1
    }
    const d = compareIdentifiers(x, y)
    if (d) {
      return d
    }
  }
  return 0
}

export function sortNewestFirst<T extends { version: string }> (versions: T[]): T[] {
  return versions.sort((a, b) => -compareVersions(a.version, b.version))
}
