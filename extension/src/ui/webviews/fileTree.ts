/** Files as the folders they are in, for a list that ticks whole folders. */

interface Folder {
  path: string;
  name: string;
  folders: Map<string, Folder>;
  /** Those directly in it. */
  own: string[];
  /** Those in it and below, in the order they are listed. */
  all: string[];
}

export interface TreeRow {
  /** Of a folder with a `/` behind it, so that no file has the same. The root's is empty. */
  key: string;
  name: string;
  level: number;
  /** The files it stands for: a file for itself. */
  files: readonly string[];
  /** Whether a folder's content is listed. A file has none. */
  open?: boolean;
}

const byName = new Intl.Collator(undefined, { numeric: true });
const newFolder = (path: string, name: string): Folder => ({ path, name, folders: new Map(), own: [], all: [] });
const nameOf = (path: string) => path.slice(path.lastIndexOf('/') + 1);

/** The folders of `paths`, under one root called `rootName`. */
export function folderTree(paths: readonly string[], rootName: string): Folder {
  const root = newFolder('', rootName);
  for (const path of paths) {
    let folder = root;
    for (const name of path.split('/').slice(0, -1)) {
      const inner = folder.folders.get(name) ?? newFolder(`${folder.path}${name}/`, name);
      folder.folders.set(name, inner);
      folder = inner;
    }
    folder.own.push(path);
  }
  arrange(root);
  return root;
}

/** Folders first and then files, each by name. */
function arrange(folder: Folder): void {
  folder.folders = new Map([...folder.folders].sort(([a], [b]) => byName.compare(a, b)));
  folder.own.sort((a, b) => byName.compare(nameOf(a), nameOf(b)));
  for (const inner of folder.folders.values()) arrange(inner);
  folder.all = [...[...folder.folders.values()].flatMap((inner) => inner.all), ...folder.own];
}

/** The rows of `folder`, less what is in folders that are not open. */
export function treeRows(folder: Folder, isOpen: (key: string) => boolean, level = 1): TreeRow[] {
  const open = isOpen(folder.path);
  const row = { key: folder.path, name: folder.name, level, files: folder.all, open };
  if (!open) return [row];
  return [
    row,
    ...[...folder.folders.values()].flatMap((inner) => treeRows(inner, isOpen, level + 1)),
    ...folder.own.map((path) => ({ key: path, name: nameOf(path), level: level + 1, files: [path] })),
  ];
}
