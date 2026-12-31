x=b
(
  set -m
  (
    if [[ $x = a* ]]; then
      case "$x$1" in
        a*|b*)
          set -E
          trap 'echo "ERR:$?:$x" >&2' ERR
          for i in 1 2 3; do
            (( n+=1 ))
            printf '<%s>\n' "28:$x:$v"
            (exit 4)
            if (( i > 1 )); then break; fi
            :
          done
          trap - ERR
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    else
      echo "no:$x"
    fi
    exit 0
  ) &
  wait -f %+
  echo "wait:$?"
)
exit "$?"
