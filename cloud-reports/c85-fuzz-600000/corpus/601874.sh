x=b
set -o pipefail
{
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    if [[ $x = b* ]]; then break; fi
    if (( $# == 0 )); then
      (
        (
          case "$x$i" in
            [ab]*)
              printf '<%s>\n' "10:$x:$i:$j"
              false
            ;;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          exit 0
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    else
      echo "no:$x"
    fi
    x+=a
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
