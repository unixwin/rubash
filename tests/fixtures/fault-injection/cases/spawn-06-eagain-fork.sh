# arm: spawn
# about: fork EAGAIN: GNU retries (FORKSLEEP_MAX, ~15 s) and then aborts a non-interactive shell with 126|128
# gnu-source: jobs.c:2305-2341 make_child (fork: retry / fork, EX_NOEXEC); sig.c:406 throw_to_top_level -> EXITPROG
# plan: spawn:ok=EAGAIN
# needs: ok
# gnu-prelude: ulimit -u 1
# gnu-user: nobody
./ok /d /c exit 0; echo "rc=$?"
echo after
