-- What the application asks the database of Supabase for. It can be executed again at any time.

begin;

-- Deletes the user who asks. Sessions and everything else of that user go with the row, except for the
-- audit log, which has the address in it.
--
-- It runs with the rights of its owner, so the empty search path matters: otherwise, whoever calls it
-- could make these names mean something else.
create or replace function public.delete_my_account()
returns void
language sql
volatile
security definer
set search_path = ''
as $$
  delete from auth.audit_log_entries where payload ->> 'actor_id' = (select auth.uid())::text;
  delete from auth.users where id = (select auth.uid());
$$;

-- New functions can be executed by everybody, and in many projects each role gets that right by name.
revoke all on function public.delete_my_account() from public, anon, authenticated, service_role;
grant execute on function public.delete_my_account() to authenticated;

-- Free projects are paused if nobody uses the database for a week. The website calls this regularly.
create or replace function public.ping()
returns integer
language sql
stable
security invoker
set search_path = ''
as $$
  select 1;
$$;

revoke all on function public.ping() from public, anon, authenticated, service_role;
grant execute on function public.ping() to anon, authenticated;

commit;
