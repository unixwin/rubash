x=by
if [[ $x = a* ]]; then
  {
    (
      (
        trap 'echo "ERR:$?:$x" >&2' ERR
        i=0
        until (( i >= 2 )); do
          (( ++i ))
          if (( i == 2 )); then continue; fi
          case "$x$i" in
            a|b?)
              printf '<%s>\n' "9:$x:$v" >&2
              [[ $x = a* ]]
            ;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          echo "iter:$?:$i"
        done
        trap - ERR
        exit 3
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  } 3>out 2>&1 >&3
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
else
  echo "no:$x"
fi
exit "$?"
