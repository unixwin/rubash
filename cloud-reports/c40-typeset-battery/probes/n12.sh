# Install an attribute through a reference to a scalar
word=lo
declare -n handle=word
declare -u handle
handle=MiX
declare -p handle word
