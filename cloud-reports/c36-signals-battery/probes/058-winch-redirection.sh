trap 'echo marker' WINCH
{ kill -WINCH $$; echo bracket; } >&2
echo separate
