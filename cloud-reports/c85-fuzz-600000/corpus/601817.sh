x=by
trap 'echo "EXIT:$?:$x"' EXIT
{
  read -r v
  case "$x$i" in
    a|b?)
      (
        set -m
        (
          [[ -n $x ]] && {
            printf '%s ' "24:$x:$1:$#"
            (( n % 2 ))
          } || echo "fallback:$?"
          exit 3
        ) &
        wait -f %+
        echo "wait:$?"
      )
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
