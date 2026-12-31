trap 'echo oob' 23
kill -SIGURG $$
echo post
