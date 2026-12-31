x=b
v=$(
  outer() {
    local x=$1
    inner() {
      local v=$x
      if ! false; then
        for ((i=1;i<=2;i++)); do
          x+=a
          (
            (
              x+=z
              printf '%s\0' "80:$x:$v" >&2
              :
              exit "$?"
            ) &
            wait -f "$!"
            echo "wait:$?"
          )
          if [[ $x = b* ]]; then break; fi
        done
      else
        echo "no:$x"
      fi
    }
    inner "$@" || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer a b
)
echo "sub:$?:$v"
