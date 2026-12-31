trap 'trap "echo inside" WINCH; kill -WINCH $$; echo done' EXIT
false
