trap 'echo obsolete' WINCH
trap 'trap - WINCH; kill -WINCH $$; echo reset' USR1
kill -USR1 $$
trap -p WINCH
