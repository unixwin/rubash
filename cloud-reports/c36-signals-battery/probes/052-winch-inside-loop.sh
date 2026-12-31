n=0
trap '((++n)); echo $i-$n' WINCH
for i in a b c; do kill -WINCH $$; echo lap; done
