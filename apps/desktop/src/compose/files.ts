// Files that are attached to the message, as opposed to pictures in its text (`images.ts`). The page
// passes on what the user drops or pastes here; it never learns where files are, and cannot ask for
// others.
import { useRef, useState } from "react";

import {
  actionAddFilePart,
  actionCancelFile,
  actionFinishFile,
  actionPickFiles,
  actionStartFile,
  errorCode,
} from "@/api";
import type { DraftAttachment } from "@/bindings/DraftAttachment";

import { PICTURE_TYPES } from "./images";

/** Only so much of a file is in the page at a time. */
export const PART_BYTES = 2 * 1024 * 1024;
/** Many mailboxes do not take larger messages, whatever the server of the sender allows. */
export const USUAL_MAX_BYTES = 25 * 1024 * 1024;

/** What the user has dropped or pasted. Browsers offer folders like files that cannot be read. */
export type Transferred = { files: File[]; folders: string[] };

export function transferred(data: DataTransfer | null): Transferred {
  const result: Transferred = { files: [], folders: [] };
  const items = [...(data?.items ?? [])].filter(({ kind }) => kind === "file");
  if (items.length === 0) {
    return { files: [...(data?.files ?? [])], folders: [] };
  }
  for (const item of items) {
    const entry = item.webkitGetAsEntry?.();
    const file = item.getAsFile();
    if (entry?.isDirectory) {
      result.folders.push(entry.name);
    } else if (file) {
      result.files.push(file);
    }
  }
  return result;
}

/** Separates the pictures that can be shown in the text from what can only be attached. */
export function splitPictures(files: readonly File[]): { pictures: File[]; others: File[] } {
  const isPicture = ({ type }: File) => PICTURE_TYPES.includes(type);
  return {
    pictures: files.filter(isPicture),
    others: files.filter((file) => !isPicture(file)),
  };
}

/** What to call the kind of a file, which its name may be too long to show. */
export function fileType(name: string | null): string {
  const extension = /[^.]\.([^.\s]{1,8})$/.exec(name ?? "")?.[1];
  return extension?.toUpperCase() ?? "";
}

/** A file on its way into the message, or one that has not made it. */
export type AddedFile = {
  key: number;
  name: string;
  size: number;
  /** Between 0 and 1, or `null` if that is not known. */
  progress: number | null;
  /** Why it was not added. */
  code: string | null;
};

export type Files = {
  /** Not those that are in the message already. */
  list: readonly AddedFile[];
  /** Lets the user choose files. */
  pick: () => Promise<void>;
  add: (what: Transferred) => void;
  /** Stops adding a file, or forgets one that has failed. */
  dismiss: (key: number) => void;
  dismissAll: () => void;
  isAdding: () => boolean;
  /** Waits until nothing is being added anymore. Returns whether all of that has worked. */
  settled: () => Promise<boolean>;
};

/**
 * Adds files one after the other, so that they keep their order and only one is in memory.
 * `onRemoved` is called for a file that got into the message although the user has cancelled that.
 */
export function useFiles(
  onAdded: (file: DraftAttachment) => void,
  onRemoved: (id: string) => void,
): Files {
  const [list, setList] = useState<readonly AddedFile[]>([]);
  const lastKey = useRef(0);
  /** Those that are waiting or being added, with their IDs once Rust knows them. */
  const adding = useRef(new Map<number, string | null>());
  const failures = useRef(0);
  const queue = useRef(Promise.resolve());

  const show = (name: string, size: number, code: string | null) => {
    lastKey.current += 1;
    const key = lastKey.current;
    if (code === null) {
      adding.current.set(key, null);
    } else {
      failures.current += 1;
    }
    setList((all) => [...all, { key, name, size, progress: null, code }]);
    return key;
  };
  const change = (key: number, news: Partial<AddedFile>) =>
    setList((all) => all.map((file) => (file.key === key ? { ...file, ...news } : file)));
  const forget = (key: number) => setList((all) => all.filter((file) => file.key !== key));

  const enqueue = (key: number, work: () => Promise<DraftAttachment | null>) => {
    queue.current = queue.current.then(async () => {
      if (!adding.current.has(key)) {
        return;
      }
      try {
        const added = await work();
        if (added !== null) {
          onAdded(added);
          if (!adding.current.has(key)) {
            onRemoved(added.id);
          }
        }
        forget(key);
      } catch (error) {
        // What was cancelled is not shown anymore.
        if (adding.current.has(key)) {
          failures.current += 1;
          change(key, { code: errorCode(error), progress: null });
        }
      } finally {
        adding.current.delete(key);
      }
    });
  };
  /** Returns `null` if the user has cancelled it. */
  const send = async (key: number, file: File) => {
    const id = await actionStartFile(file.name, file.size);
    const isWanted = () => adding.current.has(key);
    let isComplete = false;
    try {
      if (!isWanted()) {
        return null;
      }
      adding.current.set(key, id);
      for (let offset = 0; offset < file.size; offset += PART_BYTES) {
        const part = file.slice(offset, offset + PART_BYTES);
        const data = await part.arrayBuffer().catch(() => {
          // It is gone, has changed, or another program does not share it.
          throw { code: "file_unreadable" };
        });
        if (!isWanted()) {
          return null;
        }
        await actionAddFilePart(id, offset, new Uint8Array(data));
        change(key, { progress: Math.min(offset + PART_BYTES, file.size) / file.size });
      }
      isComplete = isWanted();
    } finally {
      if (!isComplete) {
        // As long as Rust waits for the rest, it does not send the message.
        await actionCancelFile(id).catch(() => {});
      }
    }
    return isComplete ? await actionFinishFile(id) : null;
  };
  const dismiss = (key: number) => {
    const id = adding.current.get(key);
    adding.current.delete(key);
    forget(key);
    if (id) {
      void actionCancelFile(id).catch(() => {});
    }
  };
  return {
    list,
    pick: async () => {
      for (const { id, name, size, code } of await actionPickFiles()) {
        const key = show(name, size, id === null ? (code ?? "file_unreadable") : null);
        if (id !== null) {
          adding.current.set(key, id);
          enqueue(key, () => actionFinishFile(id));
        }
      }
    },
    add: ({ files, folders }) => {
      for (const name of folders) {
        show(name, 0, "file_is_folder");
      }
      for (const file of files) {
        const key = show(file.name, file.size, null);
        enqueue(key, () => send(key, file));
      }
    },
    dismiss,
    dismissAll: () => {
      for (const key of [...adding.current.keys()]) {
        dismiss(key);
      }
    },
    isAdding: () => adding.current.size > 0,
    settled: async () => {
      const before = failures.current;
      // More can come while this waits.
      while (adding.current.size > 0) {
        await queue.current;
      }
      return failures.current === before;
    },
  };
}
