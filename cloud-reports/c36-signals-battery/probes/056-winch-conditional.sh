seen=no
trap 'seen=yes; false' WINCH
if kill -WINCH $$; then echo ok-$seen; else echo error-$seen; fi
