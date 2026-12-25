# Extension API

Language Check exposes a public API for other VS Code extensions to consume.

## Accessing the API

```typescript
const langCheck = vscode.extensions.getExtension('KaiErikNiermann.language-check');
if (langCheck) {
    const api = await langCheck.activate();
    // Use the API...
}
```

## API Methods

### `checkDocument(uri: Uri): Promise<Diagnostic[]>`

Check a document and return diagnostics without displaying them in the editor.

```typescript
const diagnostics = await api.checkDocument(someUri);
for (const d of diagnostics) {
    console.log(`${d.ruleId}: ${d.message} [${d.startByte}..${d.endByte}]`);
}
```

### `isRunning: boolean`

Whether the core process is running.

### `version: string`

The extension's version.

### Methods that do nothing yet

`registerIgnoreRanges`, `clearIgnoreRanges`, `registerLanguageQuery` and `registerExternalProvider` can be called, and have no effect: no check reads what they are given. Until one does, use [directives](../reference/directives.md) to ignore text, a [config-only language](../guide-config-language.md) for a new file type, and [`engines.external`](providers.md) for a checker of your own.

## Diagnostic Interface

```typescript
interface LanguageCheckDiagnostic {
    startByte: number;
    endByte: number;
    message: string;
    ruleId: string;
    unifiedId: string;
    severity: 'error' | 'warning' | 'information' | 'hint';
    suggestions: string[];
    confidence: number;
}
```
