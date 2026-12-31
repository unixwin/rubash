trap 'echo resize' WINCH
trap 'trap - DEBUG; echo before; kill -WINCH $$; echo after' DEBUG
echo command
