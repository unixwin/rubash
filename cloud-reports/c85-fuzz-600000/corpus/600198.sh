x=b
case "$x" in
  a*|b*)
    if ! false; then
      (
        set -m
        (
          {
            printf '%s\n' "70:$?:$x" >&2
            [[ $x = a* ]]
          } 3>out 2>&1 >&3
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          exit 0
        ) &
        wait %1
        echo "wait:$?"
      )
    else
      echo "no:$x"
    fi
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
