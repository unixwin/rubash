x=ab
if (( $# == 0 )); then
  case "$x" in
    a*|b*)
      trap 'echo "DEBUG:$?:$x"' DEBUG
      (
        set -m
        (
          {
            read -r v
            i=0
            while (( i < 3 )); do
              (( ++i ))
              (( n+=1 ))
              printf '%s\0' "87:$?:$x" >&2
              [[ $x = a* ]]
              if [[ $x = b* ]]; then continue; fi
              x+=a
            done
          } >>out 2>&1 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          exit 0
        ) &
        wait %1
        echo "wait:$?"
      )
      trap - DEBUG
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
else
  echo "no:$x"
fi
exit "$?"
