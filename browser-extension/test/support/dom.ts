export type DomNode = string | [string, Record<string, string | number | boolean>?, ...DomNode[]];

export interface DomDocument {
  url: string;
  frameId?: string;
  body: DomNode[];
}

const RARE_BOOLEANS = ["$checked", "$selected"] as const;
const RARE_KEYS: Record<(typeof RARE_BOOLEANS)[number], string> = {
  $checked: "inputChecked",
  $selected: "optionSelected",
};

export function domSnapshot(...documents: DomDocument[]): unknown {
  const strings: string[] = [];
  const string = (value: string): number => {
    const known = strings.indexOf(value);
    if (known !== -1) {
      return known;
    }
    strings.push(value);
    return strings.length - 1;
  };
  let nextId = 5000;
  const built = documents.map((document) => {
    const parentIndex: number[] = [];
    const nodeType: number[] = [];
    const nodeName: number[] = [];
    const nodeValue: number[] = [];
    const backendNodeId: number[] = [];
    const attributes: number[][] = [];
    const inputValue = { index: [] as number[], value: [] as number[] };
    const textValue = { index: [] as number[], value: [] as number[] };
    const rare: Record<string, { index: number[] }> = { inputChecked: { index: [] }, optionSelected: { index: [] } };
    const shadowRootType = { index: [] as number[], value: [] as number[] };
    const layout = { nodeIndex: [] as number[], bounds: [] as number[][] };
    const push = (parent: number, type: number, name: string, value: string | null, id: number | null): number => {
      const index = nodeType.length;
      parentIndex.push(parent);
      nodeType.push(type);
      nodeName.push(string(name));
      nodeValue.push(value === null ? -1 : string(value));
      backendNodeId.push(id ?? nextId++);
      attributes.push([]);
      return index;
    };
    const add = (node: DomNode, parent: number, hidden: boolean, shadow: boolean): void => {
      const mark = (index: number, inShadow: boolean): void => {
        if (inShadow) {
          shadowRootType.index.push(index);
          shadowRootType.value.push(string("open"));
        }
      };
      if (typeof node === "string") {
        const index = push(parent, 3, "#text", node, null);
        mark(index, shadow);
        if (!hidden) {
          layout.nodeIndex.push(index);
          layout.bounds.push([0, 0, 10, 10]);
        }
        return;
      }
      const [name, attrs = {}, ...children] = node;
      const id = typeof attrs["$id"] === "number" ? attrs["$id"] : null;
      const index = push(parent, 1, name, null, id);
      const inShadow = shadow || attrs["$shadow"] === true;
      mark(index, inShadow);
      const pairs: number[] = [];
      for (const [key, value] of Object.entries(attrs)) {
        if (!key.startsWith("$")) {
          pairs.push(string(key), string(String(value)));
        }
      }
      attributes[index] = pairs;
      if (typeof attrs["$value"] === "string") {
        const values = name === "TEXTAREA" ? textValue : inputValue;
        values.index.push(index);
        values.value.push(string(attrs["$value"]));
      }
      for (const key of RARE_BOOLEANS) {
        if (attrs[key] === true) {
          rare[RARE_KEYS[key]]?.index.push(index);
        }
      }
      const isHidden = hidden || attrs["$hidden"] === true;
      if (!isHidden && attrs["$contents"] !== true) {
        layout.nodeIndex.push(index);
        const box = typeof attrs["$box"] === "string" ? attrs["$box"].split(",").map(Number) : [0, 0, 10, 10];
        layout.bounds.push(box);
      }
      children.forEach((child) => add(child, index, isHidden, inShadow));
    };
    const root = push(-1, 9, "#document", null, null);
    layout.nodeIndex.push(root);
    layout.bounds.push([0, 0, 10, 10]);
    add(["HTML", {}, ["BODY", {}, ...document.body]], root, false, false);
    return {
      documentURL: string(document.url),
      baseURL: string(document.url),
      frameId: string(document.frameId ?? "main"),
      nodes: {
        parentIndex,
        nodeType,
        nodeName,
        nodeValue,
        backendNodeId,
        attributes,
        inputValue,
        textValue,
        ...rare,
        contentDocumentIndex: { index: [], value: [] },
        originURL: { index: [], value: [] },
        shadowRootType,
      },
      layout,
    };
  });
  return { strings, documents: built };
}
