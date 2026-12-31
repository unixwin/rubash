x=ab
outer() {
  local x=$1
  inner() {
    local x=$1
    if [[ -n $x ]]; then
      {
        read -r v
        case "$x$1" in
          [ab]*)
            set -o pipefail
            {
              for ((i=1;i<=2;i++)); do
                x+=z
                printf '%s\n' "15:$?:$x"
                (( n % 2 ))
                if [[ $x = b* ]]; then continue; fi
                echo "iter:$?:$i"
              done
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
          ;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      } >out 2>&1 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    else
      echo "no:$x"
    fi
    return "$?"
  }
  inner "$@"
  echo "fn:$?:$x"
}
outer "$x" b
echo "end:$?:$x"
