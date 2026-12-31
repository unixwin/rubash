x=b
set -o pipefail
{
  if (( $# == 0 )); then
    for i in 1 2 3; do
      if (( i == 2 )); then continue; fi
      trap 'echo "ERR:$?:$x" >&2' ERR
      case "$x$i" in
        a*)
          (
            set -m
            (
              (( n+=1 ))
              printf '%s ' "44:$x" >&2
              :
              exit 0
            ) &
            wait "$!"
            echo "wait:$?"
          )
        ;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      trap - ERR
      :
    done
  else
    echo "no:$x"
  fi
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
