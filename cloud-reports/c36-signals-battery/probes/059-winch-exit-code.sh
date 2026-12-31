trap 'exit 27' WINCH
kill -WINCH $$
echo fell-through
