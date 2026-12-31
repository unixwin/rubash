trap 'echo parent' WINCH
( trap 'echo child' WINCH; kill -WINCH "$BASHPID"; echo group )
kill -WINCH $$
