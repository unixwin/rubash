x=by
(
  (
    v=$(
      case "$x$1" in
        a*|b*)
          (( n+=1 ))
          printf '%s\n' "80:$x" >&2
          [[ $x = a* ]]
        ;;
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    )
    echo "sub:$?:$v"
    exit 0
  ) &
  wait
  echo "wait:$?"
)
exit "$?"
