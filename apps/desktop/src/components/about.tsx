// Who has made the application, and what others may do with it. See NOTICE and TRADEMARKS.md.
import { useState } from "react";

import { actionOpenLink } from "@/api";
import { ErrorRow, Group, Hint, Row } from "@/components/setting-rows";
import { Button } from "@/components/ui/button";
import { errorMessage, useI18n } from "@/i18n";

const AUTHOR = "DaoDreamer";
const COPYRIGHT = `© 2025-2026 ${AUTHOR} and Colimail contributors`;
const WEBSITE = "https://colimail.net";
const REPOSITORY = "https://github.com/daodreamer/colimail";

export function About() {
  const { t } = useI18n();
  const [failure, setFailure] = useState<unknown>(null);
  const link = (text: string, address: string) => (
    <Button
      variant="outline"
      size="sm"
      title={address}
      onClick={() => {
        setFailure(null);
        void actionOpenLink(address).catch(setFailure);
      }}
    >
      {text}
    </Button>
  );
  return (
    <Group title={t("about.title")}>
      <Row text={<p>{t("about.author", { name: AUTHOR })}</p>} hint={<Hint>{COPYRIGHT}</Hint>}>
        {link(t("about.website"), WEBSITE)}
        {link(t("about.source"), REPOSITORY)}
      </Row>
      <Row text={<p>{t("about.openSource")}</p>}>
        {link(t("about.license"), `${REPOSITORY}/blob/main/LICENSE`)}
      </Row>
      <Row text={<Hint>{t("about.trademark")}</Hint>}>
        {link(t("about.trademarkPolicy"), `${REPOSITORY}/blob/main/TRADEMARKS.md`)}
      </Row>
      <ErrorRow>{failure ? errorMessage(t, failure) : null}</ErrorRow>
    </Group>
  );
}
