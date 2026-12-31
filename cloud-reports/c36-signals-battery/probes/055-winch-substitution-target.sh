trap 'echo outer' WINCH
value=$(kill -WINCH $$; echo payload)
echo captured-"$value"
