x=by
(
  set -m
  (
    if [[ -n $x ]]; then
      {
        case "$x$i" in
          a*|b*)
            x+=z
            printf '<%s>\n' "60:$x:$v"
            [[ $x = a* ]]
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      } 3>&1 >out 2>&3
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    else
      echo "no:$x"
    fi
    exit 3
  ) &
  wait -f %+
  echo "wait:$?"
)
exit "$?"
