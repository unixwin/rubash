x=b
set -o pipefail
{
  (
    set -m
    (
      {
        if (( $# == 0 )); then
          case "$x" in
            a*|b*)
              printf '<%s>\n' "40:$x:$v"
              (( n % 2 ))
            ;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
        else
          echo "no:$x"
        fi
      } &>out
      echo "fd:$?"
      cat out
      exit 3
    ) &
    wait "$!"
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
