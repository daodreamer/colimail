// Says which changes a server has refused. They were undone, which would go unnoticed.
import { useQuery } from "@tanstack/react-query";

import { actionDismissFailure, actionRetryFailure, queryFailures } from "@/api";
import type { AccountView } from "@/bindings/AccountView";
import type { FailureView } from "@/bindings/FailureView";
import { Notice, ProblemIcon } from "@/components/notices";
import { Button } from "@/components/ui/button";
import { errorMessage, useI18n, type MessageKey } from "@/i18n";
import { keys } from "@/queries";

function text({ change }: FailureView): MessageKey {
  switch (change.kind) {
    case "move":
      return "failure.move";
    case "delete":
      return "failure.delete";
    case "mark":
      return change.mark === "seen"
        ? change.value
          ? "failure.read"
          : "failure.unread"
        : change.value
          ? "failure.star"
          : "failure.unstar";
    case "create_folder":
      return "failure.createFolder";
    case "rename_folder":
      return "failure.renameFolder";
    case "move_folder":
      return "failure.moveFolder";
    case "delete_folder":
      return "failure.deleteFolder";
  }
}

export function Failures({ accounts }: { accounts: readonly AccountView[] }) {
  const { t, locale } = useI18n();
  const failures = useQuery({ queryKey: keys.failures, queryFn: queryFailures }).data;
  if (!failures || failures.length === 0) {
    return null;
  }
  // An event says when they are gone. If the database fails, they stay.
  const run = (action: Promise<void>) => void action.catch(() => {});
  return (
    <Notice>
      <ul role="alert" aria-label={t("failure.label")}>
        {failures.map((failure) => (
          <li key={failure.id} className="flex flex-wrap items-center gap-x-4 gap-y-1 py-1">
            <div className="flex min-w-60 flex-1 gap-2">
              <ProblemIcon />
              <p className="min-w-0 flex-1 break-words">
                {t(text(failure), {
                  email: accounts.find(({ id }) => id === failure.accountId)?.email ?? "",
                  count: failure.messages.toLocaleString(locale),
                  name: "name" in failure.change ? failure.change.name : "",
                  newName: failure.change.kind === "rename_folder" ? failure.change.new_name : "",
                  reason: errorMessage(t, failure.code),
                })}
              </p>
            </div>
            <div className="flex shrink-0 gap-2">
              <Button variant="outline" size="sm" onClick={() => run(actionRetryFailure(failure.id))}>
                {t("failure.retry")}
              </Button>
              <Button variant="ghost" size="sm" onClick={() => run(actionDismissFailure(failure.id))}>
                {t("failure.dismiss")}
              </Button>
            </div>
          </li>
        ))}
      </ul>
    </Notice>
  );
}
