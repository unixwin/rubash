x=a
(
  (
    set -o pipefail
    {
      {
        case "$x$i" in
          a*)
            if [[ $x = a* ]]; then
              (( n+=1 ))
              printf '<%s>\n' "46:$x:$1:$#"
              :
            else
              echo "no:$x"
            fi
          ;;
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
      } 2>out
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    exit 0
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
