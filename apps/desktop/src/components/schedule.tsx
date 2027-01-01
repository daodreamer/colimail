// Chooses when a message is sent: one of the usual times, or any other one in the future.
import { useId, useState, type FormEvent } from "react";

import { actionEditUnsent, actionSchedule, actionSendNow } from "@/api";
import { Actions, Dialog, ErrorText } from "@/components/dialog";
import { Menu, type MenuPlace } from "@/components/menu";
import { Button } from "@/components/ui/button";
import { TextInput } from "@/components/ui/input";
import { Segmented } from "@/components/ui/segmented";
import { useI18n } from "@/i18n";
import type { Scheduled } from "@/outbox";
import { fieldValue, momentsOf, offsetTime, presets, useClock, useSendTime } from "@/send-time";

/** The field accepts longer years without it. */
const LATEST = "9999-12-31T23:59";

const nowInSeconds = () => Date.now() / 1000;
const below = (element: Element): MenuPlace => {
  const { left, bottom } = element.getBoundingClientRect();
  return { x: left, y: bottom + 4 };
};

/** Always rendered, because the dialog stays when the menu that has led to it closes. */
export function ScheduleMenu({
  opener,
  label,
  current,
  onChoose,
  onClose,
}: {
  /** The button under which the menu is open. */
  opener: Element | null;
  /** What choosing a time does. */
  label: string;
  /** When it is sent so far. */
  current?: number;
  onChoose: (at: number) => void;
  onClose: () => void;
}) {
  const [isCustom, setCustom] = useState(false);
  if (isCustom) {
    return (
      <CustomTime
        confirm={label}
        initial={current !== undefined && current > nowInSeconds() ? current : tomorrow()}
        onChoose={onChoose}
        onClose={() => setCustom(false)}
      />
    );
  }
  return (
    opener && (
      <UsualTimes
        opener={opener}
        label={label}
        onChoose={onChoose}
        onCustom={() => setCustom(true)}
        onClose={onClose}
      />
    )
  );
}

function UsualTimes({
  opener,
  label,
  onChoose,
  onCustom,
  onClose,
}: {
  opener: Element;
  label: string;
  onChoose: (at: number) => void;
  onCustom: () => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const timeOf = useSendTime();
  const [place] = useState(() => below(opener));
  const [usual] = useState(() => presets(new Date()));
  return (
    <Menu
      label={label}
      place={place}
      opener={opener}
      note={t("schedule.hint")}
      items={[
        ...usual.map(({ name, at }) => ({
          label: t(`schedule.${name}`),
          detail: timeOf(at),
          onChoose: () => onChoose(at),
        })),
        { label: t("schedule.custom"), onChoose: onCustom },
      ]}
      onClose={onClose}
    />
  );
}

const tomorrow = () =>
  presets(new Date()).find(({ name }) => name === "tomorrow")?.at ?? nowInSeconds();

function CustomTime({
  confirm,
  initial,
  onChoose,
  onClose,
}: {
  confirm: string;
  initial: number;
  onChoose: (at: number) => void;
  onClose: () => void;
}) {
  const { t, locale } = useI18n();
  const has24Hours = useClock();
  const [value, setValue] = useState(() => fieldValue(initial));
  /** Which one, if the clock says it twice. */
  const [which, setWhich] = useState(() => String(Math.max(0, momentsOf(value).indexOf(initial))));
  const [problem, setProblem] = useState<"schedule.skipped" | "error.time_passed" | null>(null);
  const formId = useId();
  const fieldId = useId();
  const moments = momentsOf(value);
  return (
    <Dialog title={t("schedule.customTitle")} onClose={onClose}>
      {(close) => (
        <form
          id={formId}
          // The browser would say it in its own language.
          noValidate
          className="flex flex-col items-start gap-3"
          onSubmit={(event: FormEvent) => {
            event.preventDefault();
            const at = moments[Number(which)] ?? moments[0];
            if (at === undefined) {
              setProblem("schedule.skipped");
            } else if (at <= nowInSeconds()) {
              setProblem("error.time_passed");
            } else {
              close();
              onChoose(at);
            }
          }}
        >
          <TextInput
            id={fieldId}
            type="datetime-local"
            aria-label={t("schedule.customTitle")}
            aria-invalid={problem !== null}
            min={fieldValue(nowInSeconds())}
            max={LATEST}
            value={value}
            onChange={(event) => {
              setValue(event.target.value);
              setWhich("0");
              setProblem(null);
            }}
          />
          {moments.length > 1 && (
            <Segmented
              labelledBy={fieldId}
              value={which}
              segments={moments.map((at, index) => ({
                value: String(index),
                label: offsetTime(at, locale, has24Hours),
              }))}
              onChange={(next) => {
                setWhich(next);
                setProblem(null);
              }}
            />
          )}
          {problem !== null && <ErrorText>{t(problem)}</ErrorText>}
          <Actions>
            <Button variant="outline" onClick={close}>
              {t("schedule.cancel")}
            </Button>
            <Button type="submit" form={formId} disabled={value === ""}>
              {confirm}
            </Button>
          </Actions>
        </form>
      )}
    </Dialog>
  );
}

/** What can be done with a message that waits for its time, or has missed it. */
export function ScheduledActions({
  entry: { id, state, sendAt },
  run,
}: {
  entry: Scheduled;
  run: (action: () => Promise<void>) => void;
}) {
  const { t } = useI18n();
  const [opener, setOpener] = useState<Element | null>(null);
  return (
    <>
      <Button
        variant="outline"
        size="sm"
        aria-haspopup="menu"
        aria-expanded={opener !== null}
        onClick={({ currentTarget }) => setOpener((now) => (now ? null : currentTarget))}
      >
        {t("outbox.changeTime")}
      </Button>
      <Button variant="outline" size="sm" onClick={() => run(() => actionSendNow(id))}>
        {t("outbox.sendNow")}
      </Button>
      <Button variant="outline" size="sm" onClick={() => run(() => actionEditUnsent(id))}>
        {t(state === "scheduled" ? "outbox.takeBack" : "outbox.edit")}
      </Button>
      <ScheduleMenu
        opener={opener}
        label={t("outbox.changeTime")}
        current={sendAt}
        onChoose={(at) => run(() => actionSchedule(id, at))}
        onClose={() => setOpener(null)}
      />
    </>
  );
}
