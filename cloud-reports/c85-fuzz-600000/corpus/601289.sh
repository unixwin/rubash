x=b
if (( $# == 0 )); then
  {
    set -o pipefail
    {
      case "$x" in
        a*|b*)
          (
            (
              printf '<%s>\n' "80:$x"
              :
            ) &
            wait
            echo "wait:$?"
          )
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  } 3>&1 >out 2>&3
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
else
  echo "no:$x"
fi
