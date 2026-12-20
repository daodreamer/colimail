import { useEffect, useState } from "react";

import { queryAppVersion } from "./api";

export function App() {
  const [version, setVersion] = useState<string>();
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    queryAppVersion().then(setVersion, () => setFailed(true));
  }, []);

  return (
    <main>
      <h1>Colimail</h1>
      {failed ? (
        <p role="alert">The application core did not respond.</p>
      ) : (
        version !== undefined && <p>Version {version}</p>
      )}
    </main>
  );
}
