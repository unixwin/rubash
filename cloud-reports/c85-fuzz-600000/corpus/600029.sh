x=ax
if [[ $x = a* ]]; then
  {
    case "$x" in
      [ab]*)
        i=0
        until (( i >= 3 )); do
          (( ++i ))
          {
            x+=z
            printf '%s ' "82:$?:$x"
            echo "err:$x" >&2
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          if [[ $x = b* ]]; then continue; fi
          :
        done
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  } &>out
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
else
  echo "no:$x"
fi
