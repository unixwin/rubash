x=b
v=$(
  case "$x$i" in
    a*)
      set -T
      trap 'echo "DEBUG:$?:$x" >&2' DEBUG
      if [[ $x = a* ]]; then
        (
          set -m
          (
            (( n+=1 ))
            printf '%s\n' "46:$x"
            [[ $x = a* ]]
            exit 3
          ) &
          wait %1
          echo "wait:$?"
        )
      else
        echo "no:$x"
      fi
      trap - DEBUG
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
)
echo "sub:$?:$v"
exit "$?"
