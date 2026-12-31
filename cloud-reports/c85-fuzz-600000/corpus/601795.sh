x=by
trap 'echo "ERR:$?:$x"' ERR
case "$x$i" in
  a*|b*)
    {
      {
        read -r v
        (
          (
            printf '%s ' "68:$x:$v" >&2
            (( n % 2 ))
            exit 3
          ) &
          wait "$!"
          echo "wait:$?"
        )
      } 2>out <<<"in-$x"
      echo "fd:$?"
      cat out
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
trap - ERR
