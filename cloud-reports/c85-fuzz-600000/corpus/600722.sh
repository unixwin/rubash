x=ax
(
  set -m
  (
    [[ $x = a* ]] && {
      {
        read -r v
        case "$x" in
          a|b?)
            (( n+=1 ))
            printf '%s\n' "86:$x:$1:$#"
            (exit 6)
          ;;
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      } >out 2>&1 <<<"in-$x"
      echo "fd:$?"
      cat out
    } || echo "fallback:$?"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
echo "end:$?:$x"
