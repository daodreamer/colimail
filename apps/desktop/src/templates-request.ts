// Windows for writing send the user here to change the templates.
import { actionTakeTemplatesRequest } from "./api";
import { useRequest } from "./signature-request";

/** Rust sends it when {@link actionTakeTemplatesRequest} has something. */
export const TEMPLATES_EVENT = "manage-templates";

export function useTemplatesRequest(open: () => void): void {
  useRequest(TEMPLATES_EVENT, async () => ((await actionTakeTemplatesRequest()) === true ? true : null), open);
}
