x=ax
if ! false; then
  (
    set -m
    (
      case "$x$i" in
        [ab]*)
          i=0
          until (( i >= 3 )); do
            (( ++i ))
            if (( i > 1 )); then break; fi
            v=$(
              {
                x+=z
                printf '%s ' "75:$x:$1:$#"
                false
              } 2>out
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
            )
            echo "sub:$?:$v"
            :
          done
        ;;
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      exit 3
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
else
  echo "no:$x"
fi
