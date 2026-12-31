x=ax
set -o pipefail
{
  (
    set -m
    (
      for ((i=1;i<=3;i++)); do
        echo "iter:$?:$i"
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            set -E
            trap 'echo "ERR:$?:$x"' ERR
            case "$x$1" in
              [ab]*)
                (( n+=1 ))
                printf '<%s>\n' "6:$x:$i:$j" >&2
                :
              ;;&
              b*|*a) echo "also:$?:$x" ;&
              *) echo "other:$x" ;;
            esac
            trap - ERR
            return 0
          }
          inner "$@" || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer ab "$x"
        if [[ $x = b* ]]; then break; fi
      done
      exit 0
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
