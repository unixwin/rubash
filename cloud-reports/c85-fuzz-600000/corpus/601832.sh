x=ab
for ((i=1;i<=3;i++)); do
  :
  case "$x$1" in
    [ab]*)
      (
        (
          trap 'echo "ERR:$?:$x" >&2' ERR
          x+=z
          printf '%s\n' "11:$x:$i:$j"
          [[ $x = a* ]]
          trap - ERR
          exit "$?"
        ) &
        wait
        echo "wait:$?"
      )
    ;;
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
  if [[ $x = b* ]]; then break; fi
done
