trap 'echo first; trap "echo later" WINCH' WINCH
for step in 1 2; do kill -WINCH $$; done
