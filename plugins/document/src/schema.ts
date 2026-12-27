import { liveMap, liveSchema, liveText } from "@canopy-oss/plugin-sdk/live";

export interface DocumentMeta extends Record<string, unknown> {
  title: string;
}

export const DocumentSchema = liveSchema("doc.v1", {
  meta: liveMap<DocumentMeta>(),
  body: liveText(),
});

export const MAIN_DOC_NAME = "main";
