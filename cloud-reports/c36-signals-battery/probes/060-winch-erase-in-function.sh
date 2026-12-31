trap 'echo alive' WINCH
clear() { trap - WINCH; }
clear
kill -WINCH $$
echo cleared
