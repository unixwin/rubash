x=ab
if [[ $x = a* ]]; then
  case "$x" in
    a*|b*)
      (
        (
          {
            read -r v
            printf '%s ' "7:$?:$x"
            [[ $x = a* ]]
          } 2>&1 >out <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          exit 3
        ) &
        wait
        echo "wait:$?"
      )
    ;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
else
  echo "no:$x"
fi
exit "$?"
