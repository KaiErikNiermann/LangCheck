/** `template` with `{0}`, `{1}` … replaced, as `vscode.l10n.t` does on the extension's side. */
export function fill(template: string, ...values: (string | number)[]): string {
  return template.replace(/\{(\d+)\}/g, (placeholder, index: string) => String(values[Number(index)] ?? placeholder));
}
