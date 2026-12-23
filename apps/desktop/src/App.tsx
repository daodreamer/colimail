import { QueryClient, QueryClientProvider, useQuery } from "@tanstack/react-query";
import { useEffect, useState, type ReactNode } from "react";

import { queryAppVersion } from "./api";
import { ErrorBoundary } from "./components/error-boundary";
import { Gate } from "./components/lock";
import { I18nProvider, useI18n } from "./i18n";
import { followEvents } from "./queries";
import { useSettings } from "./settings";
import { Shell } from "./Shell";
import { useTheme } from "./theme";

export function App({ client }: { client?: QueryClient }) {
  const [queryClient] = useState(() => client ?? new QueryClient());
  return (
    <ErrorBoundary>
      <Frame client={queryClient}>
        <Gate>
          <Shell />
        </Gate>
      </Frame>
    </ErrorBoundary>
  );
}

/** What every window needs around its content: settings, language, data and its changes. */
export function Frame({
  client: queryClient,
  children,
}: {
  client: QueryClient;
  children: ReactNode;
}) {
  const { theme, language } = useSettings();
  useTheme(theme);
  // Without events, nothing would ever be shown again after it changed.
  const [isDeaf, setDeaf] = useState(false);
  useEffect(() => {
    const unlisten = followEvents(queryClient);
    unlisten.catch((error: unknown) => {
      console.error("cannot listen for changes", error);
      setDeaf(true);
    });
    return () => {
      // If listening failed, there is nothing to stop.
      unlisten.then(
        (stop) => stop(),
        () => {},
      );
    };
  }, [queryClient]);
  return (
    <QueryClientProvider client={queryClient}>
      <I18nProvider language={language}>
        <div className="flex h-full flex-col">
          {isDeaf && <Banner messageKey="app.deaf" />}
          <CoreCheck />
          <div className="min-h-0 flex-1">{children}</div>
        </div>
      </I18nProvider>
    </QueryClientProvider>
  );
}

/** Says so if Rust does not answer at all, which would leave every pane empty. */
function CoreCheck() {
  const version = useQuery({ queryKey: ["version"], queryFn: queryAppVersion });
  return version.isError ? <Banner messageKey="app.noCore" /> : null;
}

function Banner({ messageKey }: { messageKey: "app.deaf" | "app.noCore" }) {
  const { t } = useI18n();
  return (
    <p role="alert" className="bg-destructive px-4 py-1.5 text-sm text-destructive-foreground">
      {t(messageKey)}
    </p>
  );
}
