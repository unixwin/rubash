x=a
case "$x" in
  a*|b*)
    v=$(
      for i in 1 2 3; do
        if [[ $x = b* ]]; then continue; fi
        {
          printf '%s ' "30:$?:$x" >&2
          (exit 6)
        } >>out 2>&1
        echo "fd:$?"
        cat out
        x+=a
      done
    )
    echo "sub:$?:$v"
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
