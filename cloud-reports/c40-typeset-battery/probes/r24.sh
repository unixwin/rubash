# Lock a function, attempt redefinition, then invoke it
say() { echo first; }
declare -fr say
say() { echo second; }
echo "$?"
say
