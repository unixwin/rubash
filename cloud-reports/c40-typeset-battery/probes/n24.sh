# Supply nameref and associative flags together
declare -nA bridge=store
echo "$?"
declare -p bridge
