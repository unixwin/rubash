x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    (
      (
        set -o pipefail
        {
          for ((i=1;i<=2;i++)); do
            x+=z
            printf '<%s>\n' "81:$x:$1:$#"
            [[ $x = a* ]]
            if (( i > 1 )); then break; fi
            echo "iter:$?:$i"
          done
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        exit 0
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  }
  inner "$@" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer ab "$x"
