import { QueryClient, QueryClientProvider, useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";

import { queryAccounts, queryAppVersion } from "./api";
import { followEvents, keys } from "./queries";

export function App({ client }: { client?: QueryClient }) {
  const [queryClient] = useState(() => client ?? new QueryClient());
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
      {isDeaf && <p role="alert">Changes are not shown. Restart the application.</p>}
      <Shell />
    </QueryClientProvider>
  );
}

// A placeholder until the layout of P2-2.
function Shell() {
  const version = useQuery({ queryKey: ["version"], queryFn: queryAppVersion });
  const accounts = useQuery({ queryKey: keys.accounts, queryFn: queryAccounts });
  return (
    <main>
      <h1>Colimail</h1>
      {version.isError ? (
        <p role="alert">The application core did not respond.</p>
      ) : (
        version.data !== undefined && <p>Version {version.data}</p>
      )}
      <ul aria-label="Accounts">
        {accounts.data?.map((account) => (
          <li key={account.id}>
            {account.email} ({account.status.state})
          </li>
        ))}
      </ul>
    </main>
  );
}
