import { test, expect } from '@playwright/test'
import { spawn } from 'node:child_process'
import { createInterface } from 'node:readline'
import { mkdirSync, writeFileSync, appendFileSync, rmSync } from 'node:fs'
import { mkdtemp, writeFile, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { themes } from '../src/model'

let stopBridge: (() => Promise<void>) | undefined
const large = process.cwd() + '/.build/large-test.csv'
const orders = process.env.FOLIO_5GB
const delimited = process.cwd() + '/.build/Separadores.dat'
test.beforeEach(async ({ page }, testInfo) => {
  const big = testInfo.title.includes('archivo grande')
  const file = big ? large : testInfo.title.includes('5 GB') ? orders : undefined
  mkdirSync('.build', { recursive: true })
  if (big) {
    writeFileSync(large, 'ID;Ciudad;Importe;Texto\r\n')
    for (let b = 0; b < 100; b++) {
      let chunk = ''
      for (let i = 0; i < 10000; i++) {
        const id = b * 10000 + i
        chunk += id + ';' + (id % 2 ? 'Sevilla' : 'Vigo') + ';' + (id % 250) + ',50;"uno;dos\ntres"\r\n'
      }
      appendFileSync(large, chunk)
    }
  }
  const child = spawn('src-tauri/target/release/examples/bridge', [], { stdio: 'pipe' })
  const queue: { resolve: (reply: object) => void; reject: (error: Error) => void }[] = []
  let failure: Error | undefined
  let closing = false
  let stderr = ''
  child.stderr.on('data', (chunk) => {
    stderr = (stderr + chunk).slice(-4096)
  })
  const fail = (error: Error) => {
    failure ??= error
    for (const pending of queue.splice(0)) pending.reject(error)
  }
  child.on('error', fail)
  child.stdin.on('error', fail)
  const closed = new Promise<void>((resolve) => {
    child.once('close', (code, signal) => {
      if (!closing || code !== 0 || queue.length)
        fail(new Error(`Bridge exited (${signal ?? code}): ${stderr}`))
      resolve()
    })
  })
  stopBridge = async () => {
    closing = true
    child.stdin.end()
    const timeout = setTimeout(() => child.kill(), 5000)
    await closed
    clearTimeout(timeout)
    if (failure) throw failure
  }
  createInterface({ input: child.stdout }).on('line', (line) => queue.shift()?.resolve(JSON.parse(line)))
  await page.exposeFunction(
    'engine',
    (request: object) =>
      new Promise((resolve, reject) => {
        if (failure || closing) return reject(failure ?? new Error('Bridge is closing'))
        queue.push({ resolve, reject })
        if (file && (request as any).action === 'open') (request as any).path = file
        child.stdin.write(JSON.stringify(request) + '\n')
      }),
  )
  await page.addInitScript((picked) => {
    Object.defineProperty(window, '__TAURI_INTERNALS__', {
      value: {
        invoke: async (method: string, args: any) => {
          if (method === 'pick') return [picked]
          if (method === 'export_groups') {
            ;(window as any).__groupRows = args.rows
            return '/tmp/Grupos.csv'
          }
          if (method === 'export_diff') {
            ;(window as any).__diffSave = args
            return 'Diferencias.tsv'
          }
          if (method === 'export_join') {
            ;(window as any).__joinSave = args
            return {
              path: 'Union_JOIN.csv',
              result: {
                columns: [],
                matchedRows: 1,
                unmatchedA: 0,
                unmatchedB: 0,
                outputRows: 1,
                manyToManyKeys: 0,
              },
            }
          }
          if (method === 'export_pivot') {
            ;(window as any).__pivotSave = args
            return { path: 'Tabla_Dinamica.csv', count: 2 }
          }
          if (method === 'export_chart_svg') {
            ;(window as any).__svgSave = args
            return '/tmp/Grafico_bar.svg'
          }
          if (method === 'export_concat') {
            ;(window as any).__concatSave = args
            return {
              path: 'Union.csv',
              result: { columns: [], omittedColumns: [], outputRows: 2, duplicatesRemoved: 0 },
            }
          }
          if (method === 'export_split') {
            ;(window as any).__splitSave = args
            return {
              directory: '/tmp/salida',
              result: { filesCreated: 2, totalRows: 4, files: [], listTruncated: false },
            }
          }
          if (method === 'export_audit') {
            ;(window as any).__auditSave = args
            return { path: 'Auditoria_Calidad.csv', count: 3 }
          }
          if (method === 'export_validation') {
            ;(window as any).__validationSave = args
            return { path: 'Incidencias_Validacion.json', count: 1 }
          }
          if (method === 'save_recipe_file') {
            ;(window as any).__recipeSave = args
            return '/tmp/receta.json'
          }
          if (method === 'load_recipe_file') {
            return {
              version: 1,
              name: 'Importada',
              description: '',
              steps: [{ kind: 'transform_column', column: 'Nombre', op: 'upper' }],
            }
          }
          if (method === 'run_recipe_batch') {
            ;(window as any).__batchSave = args
            return {
              directory: '/tmp/lote',
              result: {
                totalFiles: 1,
                succeeded: 1,
                failed: 0,
                files: [
                  {
                    inputName: 'Separadores.dat',
                    outputName: 'Separadores_procesado.csv',
                    ok: true,
                    rowsIn: 2,
                    rowsOut: 2,
                    stepsApplied: 1,
                    error: null,
                  },
                ],
              },
            }
          }
          if (method === 'export_sql') {
            ;(window as any).__sqlSave = args
            return { path: `/tmp/Resultado_SQL.${args.format}`, count: 2 }
          }
          const result = await (window as any).engine(args.request)
          if (result.error) throw new Error(result.error)
          return result.data
        },
      },
    })
  }, delimited)
  page.on('pageerror', (e) => console.error('UI', e))
  await page.goto('/')
  if (!file) await expect(page.getByText('PED-34850', { exact: true })).toBeVisible()
})
test.afterEach(async ({ page }) => {
  // Stop browser requests before closing stdin. EOF lets Rust drain pending work.
  const stop = stopBridge
  stopBridge = undefined
  try {
    await page.close()
  } finally {
    await stop?.()
    rmSync(large, { force: true })
    rmSync(delimited, { force: true })
  }
})
test('tabla, filtros combinados y vistas', async ({ page }) => {
  await page.screenshot({ path: '.build/main.png' })
  await page.getByRole('button', { name: 'Filtros', exact: true }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Columna', { exact: true }).selectOption({ label: 'Ciudad' })
  await dialog.getByLabel('Valor', { exact: true }).fill('madrid')
  await dialog.getByText('Añadir condición').click()
  await dialog.getByLabel('Columna', { exact: true }).nth(1).selectOption({ label: 'Importe' })
  await dialog.getByLabel('Operador').nth(1).selectOption('gt')
  await dialog.getByLabel('Valor', { exact: true }).nth(1).fill('500')
  await dialog.getByText('Añadir grupo').click()
  await dialog.getByLabel('Columna', { exact: true }).nth(2).selectOption({ label: 'Estado' })
  await dialog.getByLabel('Valor', { exact: true }).nth(2).fill('entregado')
  await page.screenshot({ path: '.build/filters.png' })
  await dialog.getByText('Aplicar filtros').click()
  await expect(page.locator('.resultcount')).toContainText('de 24.850')
  await expect(page.locator('.statusbar .query-time')).toHaveAccessibleName(/^Filtro .+ (ms|s)$/)
  await expect(page.locator('.tr').first()).toContainText('Madrid')
  await expect(page.locator('.tr').first()).toContainText('Entregado')
  await expect(page.locator('.th.filtered')).toHaveText(['Ciudad', 'Importe', 'Estado'])
  await page.getByText('Guardar vista', { exact: true }).click()
  await page.getByPlaceholder('Mi vista').fill('Favoritos')
  await page.getByRole('button', { name: 'Guardar', exact: true }).click()
  await expect(page.getByText('Favoritos')).toBeVisible()
  await page.getByText('Todas las filas').click()
  await expect(page.locator('.resultcount')).toHaveText('24.850 filas')
  await expect(page.locator('.query-time')).toHaveCount(0)
  await expect(page.locator('.th.filtered')).toHaveCount(0)
  await page.getByText('Favoritos').click()
  await expect(page.locator('.th.filtered')).toHaveCount(3)
  await expect(page.locator('.resultcount')).toContainText('de 24.850')
  await expect(page.locator('.query-time')).toContainText('Filtro')
  await expect(page.locator('.query-time')).toHaveAttribute('data-mode', 'cache')
})
test('edición, deshacer, rehacer, búsqueda y navegación', async ({ page }) => {
  await page.getByText('PED-34850', { exact: true }).dblclick()
  const input = page.getByLabel('Editar celda')
  await input.fill('Mi pedido editado')
  await input.press('Enter')
  await expect(page.getByText('Mi pedido editado')).toBeVisible()
  await page.getByTitle(/Deshacer/).click()
  await expect(page.getByText('PED-34850', { exact: true })).toBeVisible()
  await page.getByTitle('Rehacer').click()
  await expect(page.getByText('Mi pedido editado')).toBeVisible()
  await page.getByLabel('Buscar en la tabla').fill('Mi pedido editado')
  await expect(page.locator('.resultcount')).toContainText('1 de 24.850')
  await page.getByTitle('Borrar búsqueda').click()
  await expect(page.locator('.resultcount')).toHaveText('24.850 filas')
  await page.getByTitle(/Ir a fila/).click()
  await page.getByRole('spinbutton').fill('24850')
  await page.getByText('Ir a la fila', { exact: true }).click()
  await expect(page.getByText('PED-10001', { exact: true })).toBeVisible()
  await expect(page.getByRole('row').count()).resolves.toBeLessThan(35)
})
test('ordenación, ocultar columnas, ventana pequeña y tema', async ({ page }) => {
  await page.getByTitle('Más de 500 €', { exact: true }).click()
  await expect(page.locator('.resultcount')).toContainText('de 24.850')
  await expect(page.locator('.query-time')).toContainText('Filtro y orden')
  await expect(page.locator('.tr').first()).toContainText('6245,00')
  await page.getByTitle('Columnas', { exact: true }).click()
  await page.locator('.columns').getByText('Cliente', { exact: true }).click()
  await page.getByTitle('Columnas', { exact: true }).click()
  await expect(page.getByRole('columnheader', { name: 'Cliente' })).not.toBeVisible()
  await page.getByText('Preferencias', { exact: true }).click()
  await page.getByLabel('Apariencia').selectOption('dark')
  await page.getByText('Listo', { exact: true }).click()
  await page.setViewportSize({ width: 840, height: 600 })
  await expect(page.locator('.query-time b')).toBeInViewport()
  await page.screenshot({ path: '.build/small.png' })
  await page.getByTitle('Ocultar panel lateral').click()
  await expect(page.getByTitle('Mostrar panel lateral')).toBeVisible()
})
test('archivo grande, desplazamiento, salto y edición dentro del filtro', async ({ page }) => {
  await expect(page.locator('.resultcount')).toHaveText('1.000.000 filas')
  await page.getByTitle(/Ir a fila/).click()
  await page.getByRole('spinbutton').fill('900001')
  await page.getByText('Ir a la fila', { exact: true }).click()
  await expect(page.getByText('900000', { exact: true })).toBeInViewport()
  await page.mouse.move(600, 440)
  await page.mouse.wheel(0, 120)
  await expect(page.locator('.statusbar')).toContainText('Fila 900.004')
  await page.getByLabel('Buscar en la tabla').fill('999999')
  await expect(page.locator('.resultcount')).toHaveText('1 de 1.000.000 filas')
  await page.getByRole('gridcell', { name: 'Sevilla' }).dblclick()
  await page.getByLabel('Editar celda').fill('Madrid')
  await page.getByLabel('Editar celda').press('Enter')
  await expect(page.getByRole('gridcell', { name: 'Madrid' })).toBeVisible()
  await page.getByTitle('Borrar búsqueda').click()
  await expect(page.locator('.resultcount')).toHaveText('1.000.000 filas')
  await page.getByTitle(/Ir a fila/).click()
  await page.getByRole('spinbutton').fill('1000000')
  await page.getByText('Ir a la fila', { exact: true }).click()
  await expect(page.locator('.tr').last()).toContainText('Madrid')
  await expect(page.getByText('999999', { exact: true })).toBeInViewport()
  expect(await page.getByRole('row').count()).toBeLessThan(35)
})
test('conserva las reglas al corregir rangos y permite elegir valores', async ({ page }) => {
  await page.getByRole('button', { name: 'Filtros', exact: true }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Columna', { exact: true }).selectOption({ label: 'Importe' })
  await dialog.getByLabel('Operador').selectOption('between')
  await dialog.getByLabel('Valor', { exact: true }).fill('500')
  await expect(dialog.getByLabel('Valor', { exact: true })).toBeFocused()
  await dialog.getByLabel('Hasta').fill('5')
  await dialog.getByText('Aplicar filtros').click()
  await expect(dialog.getByRole('alert')).toContainText('límite')
  await expect(dialog.getByLabel('Valor', { exact: true })).toHaveValue('500')
  await dialog.getByLabel('Hasta').fill('1200')
  await dialog.getByText('Añadir condición').click()
  await dialog.getByLabel('Columna', { exact: true }).nth(1).selectOption({ label: 'Ciudad' })
  await dialog.getByLabel('Operador').nth(1).selectOption('in')
  await dialog.getByText('Elegir', { exact: true }).click()
  await dialog.getByRole('button', { name: 'Madrid', exact: true }).click()
  await dialog.getByRole('button', { name: 'Vigo', exact: true }).click()
  await dialog.getByText('Aplicar filtros').click()
  await expect(page.locator('.resultcount')).toContainText('de 24.850')
  await expect(page.locator('.tr').first()).toContainText(/Madrid|Vigo/)
})

test('el cronómetro conserva la última consulta si se cancela la siguiente', async ({ page }) => {
  const clock = page.locator('.statusbar .query-time')
  const search = page.getByLabel('Buscar en la tabla')
  await expect(clock).toHaveCount(0)
  await search.fill('texto-inexistente-3856')
  await expect(page.locator('.resultcount')).toHaveText('0 de 24.850 filas')
  const previous = await clock.innerText()
  await page.evaluate(() => {
    // Simulate cancellation because the test bridge handles requests serially.
    const host = (window as any).__TAURI_INTERNALS__
    const invoke = host.invoke
    let cancel: () => void
    host.invoke = (cmd: string, args: any) => {
      if (args.request.action === 'query') {
        return new Promise((_, reject) => {
          cancel = () => reject(new Error('Operación cancelada.'))
        })
      }
      if (args.request.action === 'cancel') {
        cancel()
        return Promise.resolve()
      }
      return invoke(cmd, args)
    }
  })
  await search.fill('Madrid')
  await expect(page.getByRole('timer')).toContainText('En curso')
  await expect(clock.locator('b')).toHaveText(/0,[2-9] s|[1-9]\d*,\d s/)
  await page.getByRole('button', { name: 'Cancelar', exact: true }).click()
  await expect(page.getByRole('timer')).toHaveCount(0)
  expect(await clock.innerText()).toBe(previous)
  await expect(search).toHaveValue('texto-inexistente-3856')
})

if (orders) {
  test('tiempo del filtro de referencia en los pedidos de 5 GB', async ({ page }) => {
    test.setTimeout(120000)
    const result = page.locator('.resultcount')
    const clock = page.locator('.statusbar .query-time')
    await expect(result).toHaveText('34.379.765 filas', { timeout: 60000 })
    await page.getByRole('button', { name: 'Filtros', exact: true }).click()
    const dialog = page.getByRole('dialog')
    const rules = [
      ['Ciudad', 'eq', 'Madrid'],
      ['Estado', 'eq', 'En tránsito'],
      ['Importe', 'gte', '500'],
    ]
    for (const [i, [column, op, value]] of rules.entries()) {
      if (i) await dialog.getByText('Añadir condición').click()
      await dialog.getByLabel('Columna', { exact: true }).nth(i).selectOption({ label: column })
      await dialog.getByLabel('Operador').nth(i).selectOption(op)
      await dialog.getByLabel('Valor', { exact: true }).nth(i).fill(value)
    }
    await dialog.getByText('Aplicar filtros').click()
    await expect(page.getByRole('timer')).toContainText('En curso')
    await expect(result).toHaveText('152.897 de 34.379.765 filas', { timeout: 60000 })
    await expect(clock).toHaveAccessibleName(/^Filtro (?:\d+,\d\d s|\d+ ms)$/)
    await expect(clock).toHaveAttribute('data-mode', 'parallel')
    await expect(clock).toHaveAttribute('title', /34\.379\.765 filas evaluadas/)
    await expect(page.locator('.tr').first()).toContainText('Madrid')
    await expect(page.locator('.tr').first()).toContainText('PED-00000077')
    console.log('Filtro sin caché', await clock.locator('b').innerText())
    await page.screenshot({ path: '.build/tiempo-pedidos.png' })
    await page.getByTitle('Cambiar opciones de lectura').click()
    await expect(dialog.locator('.widthtag')).toHaveText('17 columnas')
    await expect(dialog.getByRole('table')).toContainText('PED-00000001')
    await dialog.getByLabel('Separador', { exact: true }).selectOption(':')
    await expect(dialog.locator('.widthtag')).toHaveText('1 columna')
    await dialog.getByLabel('Separador', { exact: true }).selectOption('')
    await expect(dialog.locator('.previewsummary')).toContainText('Detectado · Punto y coma')
    await page.screenshot({ path: '.build/preview-pedidos.png' })
    await dialog.getByRole('button', { name: 'Cancelar' }).click()
    await expect(result).toHaveText('152.897 de 34.379.765 filas')
    await expect(clock).toHaveAttribute('data-mode', 'parallel')
    await page.setViewportSize({ width: 800, height: 540 })
    await expect(clock.locator('b')).toBeInViewport()
    await expect(page.getByTitle('Cambiar opciones de lectura')).toBeInViewport({ ratio: 1 })
    await page.screenshot({ path: '.build/tiempo-pedidos-compacta.png' })
    await page.setViewportSize({ width: 1390, height: 870 })
    const reopen = async () => page.getByRole('button', { name: /^Filtros/ }).click()
    await reopen()
    await dialog.getByText('Aplicar filtros').click()
    await expect(clock).toHaveAttribute('data-mode', 'cache')
    await expect(result).toHaveText('152.897 de 34.379.765 filas')
    console.log('Repetición', await clock.locator('b').innerText())
    await reopen()
    await dialog.getByText('Añadir condición').click()
    await dialog.getByLabel('Columna', { exact: true }).nth(3).selectOption({ label: 'Canal' })
    await dialog.getByLabel('Operador').nth(3).selectOption('eq')
    await dialog.getByLabel('Valor', { exact: true }).nth(3).fill('Web')
    await dialog.getByText('Aplicar filtros').click()
    await expect(result).toHaveText('35.738 de 34.379.765 filas', { timeout: 60000 })
    await expect(clock).toHaveAttribute('data-mode', 'incremental')
    await expect(clock).toHaveAttribute('title', /152\.897 filas evaluadas/)
    console.log('Refinar con Canal Web', await clock.locator('b').innerText())
    await page.screenshot({ path: '.build/tiempo-incremental.png' })
    const btn = (name: string) => page.getByRole('button', { name, exact: true })
    await btn('Añadir').click()
    await btn('Añadir columna').click()
    await dialog.getByLabel('Nombre de la columna').fill('Revisión')
    await dialog.getByLabel('Posición').selectOption('0')
    await dialog.getByLabel('Valor inicial (opcional)').fill('Pendiente')
    await dialog.getByRole('button', { name: 'Añadir columna' }).click()
    await expect(page.locator('.tr').first()).toContainText('Pendiente')
    await expect(result).toHaveText('35.738 de 34.379.765 filas')
    await btn('Añadir').click()
    await btn('Añadir fila').click()
    await dialog.getByRole('spinbutton').fill('1')
    for (const [field, value] of [
      ['Pedido', 'PED-PRUEBA'],
      ['Ciudad', 'Madrid'],
      ['Estado', 'En tránsito'],
      ['Importe', '500,00'],
      ['Canal', 'Web'],
    ]) {
      await dialog.getByLabel(field, { exact: true }).fill(value)
    }
    await dialog.getByRole('button', { name: 'Añadir fila' }).click()
    await expect(result).toHaveText('35.739 de 34.379.766 filas')
    await expect(page.locator('.tr').first()).toContainText('PED-PRUEBA')
    await reopen()
    await dialog.getByText('Aplicar filtros').click()
    await expect(clock).toHaveAttribute('title', /34\.379\.766 filas evaluadas/, { timeout: 60000 })
    await expect(result).toHaveText('35.739 de 34.379.766 filas')
    await expect(page.locator('.tr').first()).toContainText('PED-PRUEBA')
    console.log('Cuatro condiciones tras insertar fila y columna', await clock.locator('b').innerText())
    await btn('Opciones de fila 1').click()
    await btn('Eliminar fila').click()
    await dialog.getByRole('button', { name: 'Eliminar fila' }).click()
    await expect(result).toHaveText('35.738 de 34.379.765 filas')
    await page.getByTitle(/Deshacer/).click()
    await expect(page.locator('.tr').first()).toContainText('PED-PRUEBA')
    await page.locator('.tr').first().getByText('Madrid', { exact: true }).click()
    await page.keyboard.press('Delete')
    await expect(result).toHaveText('35.738 de 34.379.766 filas')
    await expect(page.locator('.tr').first()).toContainText('Madrid')
    await expect(page.locator('[aria-selected="true"][role="gridcell"]')).toHaveCount(0)
    await page.keyboard.press('Delete')
    await expect(result).toHaveText('35.738 de 34.379.766 filas')
  })
}

test('inserta, edita y borra filas y datos con historial', async ({ page }) => {
  const btn = (name: string) => page.getByRole('button', { name, exact: true })
  const dlg = page.getByRole('dialog')
  await btn('Opciones de fila 1').click()
  await btn('Insertar fila encima').click()
  await expect(dlg.getByRole('spinbutton')).toHaveValue('1')
  const fields = dlg.locator('textarea')
  await fields.first().fill('PED-R1')
  await fields.nth(1).fill('2031-02-01')
  await page.screenshot({ path: '.build/insert-row.png' })
  await dlg.getByRole('button', { name: 'Añadir fila' }).click()
  await expect(page.locator('.tr').first()).toContainText('PED-R1')
  await expect(page.locator('.resultcount')).toHaveText('24.851 filas')
  await btn('Opciones de fila 1').click()
  await btn('Editar fila').click()
  await expect(fields.first()).toHaveValue('PED-R1')
  await fields.first().fill('PED-R2')
  await fields.nth(1).fill('2032-03-02')
  await btn('Guardar cambios').click()
  await expect(page.locator('.tr').first()).toContainText('PED-R2')
  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.tr').first()).toContainText('PED-R1')
  await expect(page.locator('.tr').first()).toContainText('2031-02-01')
  await page.getByText('PED-R1', { exact: true }).click()
  await page.getByRole('grid').evaluate((grid) => {
    const clipboardData = new DataTransfer()
    clipboardData.setData('text/plain', 'PED-PEGADO\t2033-01-02\r\n')
    grid.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true }))
  })
  await expect(page.locator('.tr').first()).toContainText('PED-PEGADO')
  await expect(page.locator('.tr').first()).toContainText('2033-01-02')
  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.tr').first()).toContainText('2031-02-01')
  await page.getByText('PED-R1', { exact: true }).click()
  await page.keyboard.press('Delete')
  await expect(page.getByText('PED-R1', { exact: true })).toHaveCount(0)
  await page.getByTitle(/Deshacer/).click()
  await page.getByText('PED-R1', { exact: true }).click({ button: 'right' })
  await btn('Eliminar fila').click()
  await dlg.getByRole('button', { name: 'Eliminar fila' }).click()
  await expect(page.locator('.resultcount')).toHaveText('24.850 filas')
  await expect(page.locator('.tr').first()).toContainText('PED-34850')
  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.tr').first()).toContainText('PED-R1')
  await btn('Rehacer').click()
  await expect(page.locator('.tr').first()).toContainText('PED-34850')
})

test('añade columnas, valida los nombres y mantiene los datos al deshacer', async ({ page }) => {
  const btn = (name: string) => page.getByRole('button', { name, exact: true })
  const dlg = page.getByRole('dialog')
  await btn('Añadir').click()
  await btn('Añadir columna').click()
  await dlg.getByLabel('Nombre de la columna').fill('Cliente')
  await dlg.getByRole('button', { name: 'Añadir columna' }).click()
  await expect(dlg.getByRole('alert')).toContainText('Ya hay')
  await dlg.getByLabel('Nombre de la columna').fill('Revisión')
  await dlg.getByLabel('Posición').selectOption('1')
  await dlg.getByLabel('Valor inicial (opcional)').fill('Sin revisar')
  await page.screenshot({ path: '.build/insert-column.png' })
  await dlg.getByRole('button', { name: 'Añadir columna' }).click()
  await expect(page.locator('.tr').first()).toContainText('Sin revisar')
  await page.getByText('Sin revisar', { exact: true }).first().dblclick()
  await page.getByLabel('Editar celda').fill('Listo')
  await page.getByLabel('Editar celda').press('Enter')
  await expect(page.locator('.tr').first()).toContainText('Listo')
  await btn('Revisión').click()
  await page.screenshot({ path: '.build/header-structure.png' })
  await btn('Eliminar columna').click()
  await dlg.getByRole('button', { name: 'Eliminar columna' }).click()
  await expect(btn('Revisión')).toHaveCount(0)
  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.tr').first()).toContainText('Listo')
  await page.setViewportSize({ width: 800, height: 540 })
  await expect(btn('Añadir')).toBeInViewport({ ratio: 1 })
  await expect(page.getByTitle('Altura de filas')).toBeInViewport({ ratio: 1 })
  await btn('Añadir').click()
  await btn('Añadir fila').click()
  await expect(dlg.getByLabel('Revisión', { exact: true })).toHaveValue('Sin revisar')
  await dlg.getByRole('button', { name: 'Añadir fila' }).click()
  await expect(page.locator('.tr').last()).toContainText('Sin revisar')
  await expect(page.locator('.newrow')).toBeInViewport()
})

test('vista previa de un archivo nuevo con separador personalizado y cabecera', async ({ page }) => {
  writeFileSync(
    delimited,
    'Pedido<|>Ciudad<|>Nota\r\n1001<|>Madrid<|>"Entrega <|> mañana"\r\n1002<|>Vigo<|>"Dos\nlíneas"\r\n1003<|>Sevilla<|>En ruta\r\n',
  )
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  const dialog = page.getByRole('dialog')
  const sep = dialog.getByLabel('Separador', { exact: true })
  const apply = dialog.getByRole('button', { name: 'Abrir archivo' })
  await expect(dialog.locator('.previewsummary')).toContainText('Detectado')
  await sep.selectOption('custom')
  await expect(apply).toBeDisabled()
  const literal = dialog.getByLabel('Separador personalizado')
  await literal.fill('"')
  await expect(dialog.getByRole('alert')).toContainText('comillas')
  await expect(literal).toBeFocused()
  await expect(apply).toBeDisabled()
  await literal.fill('<')
  await literal.fill('<|>')
  await expect(dialog.locator('.widthtag')).toHaveText('3 columnas')
  await expect(literal).toBeFocused()
  await expect(dialog.getByRole('cell', { name: 'Entrega <|> mañana' })).toBeVisible()
  await expect(dialog.getByRole('columnheader', { name: 'Ciudad' })).toBeVisible()
  await page.screenshot({ path: '.build/preview-custom.png' })
  await dialog.getByLabel('Usar la primera fila como cabecera').uncheck()
  await expect(dialog.getByRole('columnheader', { name: 'Columna 2' })).toBeVisible()
  await expect(dialog.getByRole('cell', { name: 'Pedido' })).toBeVisible()
  await dialog.getByLabel('Usar la primera fila como cabecera').check()
  await expect(dialog.getByRole('columnheader', { name: 'Ciudad' })).toBeVisible()
  await apply.click()
  await expect(page.locator('.resultcount')).toHaveText('3 filas')
  await expect(page.locator('.tr').first()).toContainText('Entrega <|> mañana')
  await expect(page.locator('.separator-info')).toContainText('Personalizado (<|>)')
  await page.getByTitle('Cambiar opciones de lectura').click()
  await expect(literal).toHaveValue('<|>')
  await expect(dialog.locator('.widthtag')).toHaveText('3 columnas')
  await page.setViewportSize({ width: 800, height: 530 })
  await expect(dialog.getByRole('button', { name: 'Volver a leer' })).toBeInViewport()
  await page.screenshot({ path: '.build/preview-small.png' })
  await sep.selectOption('#')
  await expect(dialog.locator('.widthtag')).toHaveText('1 columna')
  await dialog.getByRole('button', { name: 'Cancelar' }).click()
  await expect(page.locator('.tr').first()).toContainText('Entrega <|> mañana')
})

test('vista previa de espacios, validación de cambios y relectura', async ({ page }) => {
  writeFileSync(delimited, 'id    ciudad    coste\n1   "Nueva York"  20\n2   Madrid 30\n')
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog.locator('.previewsummary')).toContainText('Uno o más espacios')
  await expect(dialog.locator('.widthtag')).toHaveText('3 columnas')
  await dialog.getByRole('button', { name: 'Abrir archivo' }).click()
  await expect(page.locator('.resultcount')).toHaveText('2 filas')
  await page.getByText('Nueva York', { exact: true }).dblclick()
  await page.getByLabel('Editar celda').fill('A Coruña')
  await page.getByLabel('Editar celda').press('Enter')
  await expect(page.locator('.tr').first()).toContainText('A Coruña')
  await page.getByTitle('Cambiar opciones de lectura').click()
  await dialog.getByLabel('Separador', { exact: true }).selectOption(' ')
  await expect(dialog.locator('.readwarning')).toContainText('distinto número')
  await dialog.getByRole('button', { name: 'Volver a leer' }).click()
  await expect(dialog).toContainText('Descartar los cambios')
  await dialog.getByRole('button', { name: 'Cancelar' }).click()
  await expect(page.locator('.tr').first()).toContainText('A Coruña')
  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.tr').first()).toContainText('Nueva York')
  await page.getByTitle('Cambiar opciones de lectura').click()
  await dialog.getByLabel('Separador', { exact: true }).selectOption(' ')
  await expect(dialog.locator('.widthtag')).toHaveText('9 columnas')
  await dialog.getByRole('button', { name: 'Volver a leer' }).click()
  await expect(page.locator('.separator-info')).toContainText('Espacio simple')
  await expect(page.locator('.titleblock')).toContainText('9 columnas')
})

test('la vista previa muestra todos los avisos aplicables a la vez', async ({ page }) => {
  writeFileSync(delimited, 'a;b\n1;2\n3;"' + 'x'.repeat(140_000) + '"\n')
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Separador', { exact: true }).selectOption('#')
  await expect(dialog.locator('.readwarning')).toHaveCount(2)
  await expect(dialog.locator('.readwarning').nth(0)).toContainText('una columna')
  await expect(dialog.locator('.readwarning').nth(1)).toContainText('128 KiB')
  await dialog.getByRole('button', { name: 'Cancelar' }).click()
})

test('estadísticas de columna, filtro desde top, opciones de guardado y Enter en vista previa', async ({
  page,
}) => {
  await page.getByRole('button', { name: 'Importe', exact: true }).click()
  await page.getByRole('button', { name: 'Estadísticas de columna' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog).toContainText('24.850 filas')
  await expect(dialog).toContainText('Suma')
  await expect(dialog).toContainText('Media')
  await dialog.getByRole('button', { name: 'Listo', exact: true }).click()

  await page.getByRole('button', { name: 'Ciudad', exact: true }).click()
  await page.getByRole('button', { name: 'Estadísticas de columna' }).click()
  await expect(dialog).toContainText('Valores más frecuentes')
  const firstTop = dialog.locator('.toprow').first()
  const city = await firstTop.locator('.ellipsis').innerText()
  await firstTop.click()
  await expect(page.locator('.resultcount')).toContainText('de 24.850')
  await expect(page.locator('.tr').first()).toContainText(city)

  await page.getByTitle('Columnas', { exact: true }).click()
  await page.locator('.columns').getByText('Cliente', { exact: true }).click()
  await page.getByTitle('Columnas', { exact: true }).click()
  await page.getByRole('button', { name: 'Guardar como' }).click()
  await expect(dialog).toContainText('Añadir BOM UTF-8')
  await expect(dialog).toContainText('Exportar solo las columnas visibles (7 de 8)')
  await dialog.getByRole('button', { name: 'Cancelar' }).click()

  writeFileSync(delimited, 'a%%b\n1%%2\n3%%4\n')
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  await dialog.getByLabel('Separador', { exact: true }).selectOption('custom')
  const literal = dialog.getByLabel('Separador personalizado')
  await literal.fill('%%')
  await expect(dialog.locator('.widthtag')).toHaveText('2 columnas')
  await literal.press('Enter')
  await expect(page.locator('.resultcount')).toHaveText('2 filas')
  await expect(page.locator('.separator-info')).toContainText('Personalizado (%%)')
})

test('vista previa y opciones de guardado para JSON con profundidad configurable', async ({ page }) => {
  writeFileSync(
    delimited,
    JSON.stringify([
      {
        id: 1,
        cliente: { dir: { ciudad: 'Madrid', cp: { num: 28001 } } },
        tags: ['vip', 'web'],
      },
      {
        id: 2,
        cliente: { dir: { ciudad: 'Vigo', cp: { num: 36201 } } },
        tags: ['nuevo'],
      },
    ]),
  )
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog.locator('.previewsummary')).toContainText('JSON · 3 niveles')
  await expect(dialog.getByRole('columnheader', { name: 'cliente.dir.ciudad' })).toBeVisible()
  await expect(dialog.getByRole('cell', { name: '{"num":28001}' })).toBeVisible()

  const depth = dialog.getByLabel('Profundidad del JSON')
  await depth.selectOption('1')
  await expect(dialog.locator('.previewsummary')).toContainText('JSON · 1 nivel')
  await expect(dialog.getByRole('columnheader', { name: 'cliente' })).toBeVisible()

  await depth.selectOption('4')
  await expect(dialog.getByRole('columnheader', { name: 'cliente.dir.cp.num' })).toBeVisible()
  await expect(dialog.getByRole('cell', { name: '28001', exact: true })).toBeVisible()
  await expect(dialog.getByRole('columnheader', { name: 'cliente.dir.ciudad' })).toBeVisible()
  await dialog.getByRole('button', { name: 'Abrir archivo' }).click()

  await expect(page.locator('.resultcount')).toHaveText('2 filas')
  await expect(page.locator('.separator-info')).toContainText('JSON · 4 niveles')
  await page.getByRole('button', { name: 'Guardar como' }).click()
  const format = dialog.getByLabel('Formato', { exact: true })
  await expect(format).toHaveValue('json')
  await expect(dialog).not.toContainText('Añadir BOM UTF-8')
  await format.selectOption('csv')
  await expect(dialog).toContainText('Añadir BOM UTF-8')
  await format.selectOption('jsonl')
  await expect(dialog).not.toContainText('Añadir BOM UTF-8')
  await dialog.getByRole('button', { name: 'Cancelar' }).click()
})

test('cambia entre temas visuales y persiste el tema elegido', async ({ page }) => {
  const initialBg = await page.evaluate(() => getComputedStyle(document.documentElement).backgroundColor)
  await page.getByText('Preferencias', { exact: true }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('button', { name: 'Papel', exact: true }).click()
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'paper')
  const paperBg = await page.evaluate(() => getComputedStyle(document.documentElement).backgroundColor)
  expect(paperBg).not.toBe(initialBg)

  await dialog.getByRole('button', { name: 'Noche nórdica', exact: true }).click()
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'nord')
  await expect(dialog.getByRole('button', { name: 'Noche nórdica', exact: true })).toHaveAttribute(
    'aria-pressed',
    'true',
  )

  await dialog.getByLabel('Apariencia').selectOption('midnight')
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'midnight')
  await dialog.getByText('Listo', { exact: true }).click()

  await page.reload()
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'midnight')
})

test('los temas con la barra lateral en color se leen en la tabla y en la barra', async ({ page }) => {
  const coloured = ['dawn', 'latte', 'aubergine', 'dracula', 'arctic', 'tokyo', 'gruvbox', 'synthwave']
  for (const theme of coloured) {
    await page.evaluate((id) => (document.documentElement.dataset.theme = id), theme)
    await expect(page.locator('aside')).toHaveCSS('background-image', /linear-gradient/)
    const low = await page.evaluate(() => {
      const luminance = (hex: string) => {
        const [r, g, b] = [1, 3, 5]
          .map((i) => parseInt(hex.slice(i, i + 2), 16) / 255)
          .map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4))
        return r * 0.2126 + g * 0.7152 + b * 0.0722
      }
      const bad: string[] = []
      const check = (el: Element, texts: string[], surfaces: string[]) => {
        const style = getComputedStyle(el)
        const colors = (name: string) => style.getPropertyValue('--' + name).match(/#[0-9a-f]{6}/g) ?? []
        for (const text of texts)
          for (const surface of surfaces)
            for (const a of colors(text))
              for (const b of colors(surface)) {
                const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p)
                if ((x + 0.05) / (y + 0.05) < 4.5) bad.push(`${el.tagName} ${text} ${a} / ${surface} ${b}`)
              }
      }
      const root = document.documentElement
      const aside = document.querySelector('aside')!
      check(root, ['ink', 'text', 'sub', 'muted', 'brand'], ['bg', 'side', 'header', 'row', 'hover'])
      check(root, ['text', 'brand'], ['soft', 'tint'])
      for (const tone of ['green', 'blue', 'amber', 'red']) check(root, [tone], ['bg', tone + 'Bg'])
      check(aside, ['ink', 'text', 'sub', 'muted', 'brand'], ['side', 'bg', 'hover', 'soft'])
      for (const el of [root, aside]) check(el, ['onPrimary'], ['primary', 'strong'])
      return bad
    })
    expect(low, theme).toEqual([])
  }
})

test('ordenación por varias columnas, fijar y reordenar columnas', async ({ page }) => {
  await page.getByRole('button', { name: 'Ordenar', exact: true }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Columna', { exact: true }).selectOption({ label: 'Ciudad' })
  await dialog.getByLabel('Orden', { exact: true }).selectOption('asc')
  await dialog.getByRole('button', { name: 'Añadir criterio' }).click()
  await dialog.getByLabel('Columna 2', { exact: true }).selectOption({ label: 'Importe' })
  await dialog.getByLabel('Orden 2', { exact: true }).selectOption('desc')
  await dialog.getByRole('button', { name: 'Ordenar', exact: true }).click()

  await expect(page.locator('.activebar')).toContainText('Ciudad ↑ · Importe ↓')
  await expect(page.getByRole('columnheader', { name: /Ciudad/ }).locator('.sortorder')).toHaveText('1')
  await expect(page.getByRole('columnheader', { name: /Importe/ }).locator('.sortorder')).toHaveText('2')

  await page.getByRole('button', { name: 'Pedido', exact: true }).click()
  await page.getByRole('button', { name: 'Fijar hasta aquí' }).click()
  await expect(page.getByRole('columnheader', { name: /Pedido/ })).toHaveClass(/frozen/)

  await page.getByRole('button', { name: 'Fecha', exact: true }).click()
  await page.getByRole('button', { name: 'Mover a la derecha' }).click()
  const thirdHeader = page.getByRole('columnheader').nth(2)
  await expect(thirdHeader).toContainText('Fecha')
})

test('buscar y reemplazar con vista previa y deshacer atómico', async ({ page }) => {
  await page.getByRole('button', { name: 'Reemplazar', exact: true }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Buscar', { exact: true }).fill('En tránsito')
  await expect(dialog.locator('.replacepreview')).toContainText('coincidencias')
  await expect(dialog.getByLabel('Buscar', { exact: true })).toBeFocused()
  await dialog.getByLabel('Reemplazar por', { exact: true }).fill('En reparto')
  await dialog.getByLabel('Columna', { exact: true }).selectOption({ label: 'Estado' })
  await expect(dialog.locator('.replacepreview')).toContainText('coincidencias')
  await dialog.getByRole('button', { name: 'Reemplazar todo' }).click()
  await expect(page.locator('.toast')).toContainText('Reemplazadas')

  await page.getByLabel('Buscar en la tabla').fill('En reparto')
  await expect(page.locator('.resultcount')).toHaveText('5.878 de 24.850 filas')
  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.resultcount')).toHaveText('0 de 24.850 filas')
})

test('selección de rango muestra resumen instantáneo en la barra inferior', async ({ page }) => {
  const firstAmount = page.locator('.tr').nth(0).locator('.td.number').nth(1)
  const thirdAmount = page.locator('.tr').nth(2).locator('.td.number').nth(1)
  await firstAmount.click()
  await thirdAmount.click({ modifiers: ['Shift'] })
  await expect(page.locator('.statusbar .selsummary')).toContainText('3 celdas')
  await expect(page.locator('.statusbar .selsummary')).toContainText('Suma')
  await expect(page.locator('.statusbar .selsummary')).toContainText('Media')
})

test('agrupar por exporta más de 500 grupos y evita resultados obsoletos', async ({ page }) => {
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Agrupar por…' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog.getByText(/Elige las columnas y pulsa/)).toBeVisible()
  const save = dialog.getByRole('button', { name: 'Exportar CSV' })
  await dialog.getByLabel('Calcular sobre').selectOption('')
  await dialog.getByRole('button', { name: 'Calcular', exact: true }).click()
  // Wait for the full 24,850-group calculation before checking the preview limit.
  await expect(save).toBeEnabled({ timeout: 20_000 })
  await expect(dialog.locator('.grouptable tbody tr')).toHaveCount(500)
  await save.click()
  await expect(dialog.getByRole('status')).toContainText('Grupos.csv')
  const rows = await page.evaluate(() => (window as any).__groupRows)
  expect(rows).toHaveLength(24851)
  expect(rows[0]).toEqual(['Pedido', 'Filas'])
  await dialog.getByLabel('Agrupar por', { exact: true }).selectOption({ label: 'Ciudad' })
  await expect(save).toHaveCount(0)
})

test('comparar abre el segundo archivo sin perder el original y permite volver a configurar', async ({
  page,
}) => {
  writeFileSync(delimited, 'Pedido;Ciudad\nPED-34850;Vigo\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Comparar con otro archivo…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('button', { name: 'Abrir segundo archivo…' }).click()
  await expect(dialog.getByLabel('Comparar con').locator('option:checked')).toHaveText('Separadores.dat')
  await expect(page.locator('.filename h1')).toHaveText('Pedidos.csv')
  await dialog.getByLabel('Emparejar por', { exact: true }).selectOption({ label: 'Pedido' })
  await page.screenshot({ path: '.build/diff-config.png' })
  await dialog.getByRole('button', { name: 'Comparar', exact: true }).click()
  await expect(dialog.locator('.statsgrid')).toContainText('24.849')
  await dialog.getByRole('button', { name: 'Cambiar configuración' }).click()
  await expect(dialog.getByLabel('Emparejar por', { exact: true })).toHaveValue('0')
})

test('agrupar por calcula resumen y filtra al hacer clic', async ({ page }) => {
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Agrupar por…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Agrupar por', { exact: true }).selectOption({ label: 'Ciudad' })
  await dialog.getByLabel('Calcular sobre', { exact: true }).selectOption({ label: 'Importe' })
  await dialog.getByRole('button', { name: 'Calcular', exact: true }).click()
  const madridRow = dialog.locator('.grouptable tbody tr', { hasText: 'Madrid' }).first()
  await expect(madridRow).toBeVisible()
  await dialog.getByRole('button', { name: 'Exportar CSV' }).click()
  const groups = await page.evaluate(() => (window as any).__groupRows)
  expect(groups[0]).toEqual(['Ciudad', 'Filas', 'Numéricos', 'Suma', 'Promedio', 'Mínimo', 'Máximo'])
  expect(groups.find((row: string[]) => row[0] === 'Madrid')).toHaveLength(7)
  await madridRow.click()
  await expect(page.locator('.activebar')).toContainText('Ciudad')
  await expect(page.locator('.activebar')).toContainText('Madrid')
})

test('duplicados previsualiza, filtra, elimina y deshace', async ({ page }) => {
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Buscar duplicados…' }).click()
  const dialog = page.getByRole('dialog')
  // Desmarcar Pedido (único) y marcar Estado (pocos grupos duplicados)
  await dialog.getByRole('button', { name: 'Ninguna', exact: true }).click()
  await dialog.locator('.dupcols label', { hasText: 'Ciudad' }).click()
  await dialog.getByRole('button', { name: 'Analizar', exact: true }).click()
  await expect(dialog.locator('.replacepreview')).toContainText('redundantes')

  await dialog.getByRole('button', { name: 'Ver duplicados en tabla' }).click()
  await expect(page.locator('.toast')).toContainText('Mostrando')

  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Buscar duplicados…' }).click()
  const dialog2 = page.getByRole('dialog')
  await dialog2.getByRole('button', { name: 'Ninguna', exact: true }).click()
  await dialog2.locator('.dupcols label', { hasText: 'Ciudad' }).click()
  await dialog2.getByRole('button', { name: 'Analizar', exact: true }).click()
  await dialog2.getByRole('button', { name: 'Eliminar duplicados' }).click()
  await expect(page.locator('.toast')).toContainText('Eliminadas')

  // Al deshacer se recuperan todas las filas originales
  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.resultcount')).toHaveText('24.850 filas')
})

test('transformar columna previsualiza, aplica y deshace', async ({ page }) => {
  await page.getByRole('button', { name: 'Ciudad', exact: true }).click()
  await page.getByRole('button', { name: 'Transformar columna…' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog.getByLabel('Columna', { exact: true })).toHaveValue(/\d+/)
  await dialog.getByLabel('Transformación', { exact: true }).selectOption('upper')
  await dialog.getByRole('button', { name: 'Previsualizar', exact: true }).click()
  await expect(dialog.locator('.replacepreview')).toContainText('Cambiarán')
  await dialog.getByRole('button', { name: 'Aplicar', exact: true }).click()
  await expect(page.locator('.toast')).toContainText('Transformadas')
  await expect(page.locator('.tr').first()).toContainText(
    /MADRID|BARCELONA|VALENCIA|SEVILLA|BILBAO|MÁLAGA|ZARAGOZA|VIGO/,
  )

  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.tr').first()).not.toContainText(
    /MADRID|BARCELONA|VALENCIA|SEVILLA|BILBAO|MÁLAGA|ZARAGOZA|VIGO/,
  )
})

test('vista previa y apertura de archivo .gz y opción de exportar a Excel (.xlsx)', async ({ page }) => {
  const { gzipSync } = await import('node:zlib')
  // Comprobar que el diálogo Guardar como incluye Excel (.xlsx)
  await page.getByRole('button', { name: 'Guardar como', exact: true }).click()
  const saveDlg = page.getByRole('dialog')
  await saveDlg.getByLabel('Formato', { exact: true }).selectOption('xlsx')
  await expect(saveDlg).toContainText('Excel (.xlsx)')
  await saveDlg.getByRole('button', { name: 'Cancelar', exact: true }).click()

  // Comprobar vista previa y apertura de archivo comprimido con gzip
  writeFileSync(delimited, gzipSync(Buffer.from('Ciudad;Importe\nMadrid;120,5\nVigo;80\n', 'utf8')))
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  const prevDlg = page.getByRole('dialog')
  await expect(prevDlg.locator('.previewsummary')).toContainText('GZ')
  await expect(prevDlg.locator('table')).toContainText('Madrid')
  await prevDlg.getByRole('button', { name: 'Abrir archivo', exact: true }).click()
  await expect(page.locator('.statusbar')).toContainText('GZ')
  await expect(page.locator('.resultcount')).toHaveText('2 filas')
})

test('copiar fila como JSON, Markdown y SQL INSERT escapa correctamente', async ({ page }) => {
  await mockClipboard(page)
  writeFileSync(delimited, 'Codigo;Nota;Precio\n08001;"O\'Brien | A";12,50\n')
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  await page.getByRole('dialog').getByRole('button', { name: 'Abrir archivo', exact: true }).click()
  await expect(page.locator('.resultcount')).toHaveText('1 filas')

  const rowBtn = page.locator('.tr .index .rowactions').first()
  await rowBtn.click()
  await page.getByRole('button', { name: 'Copiar como JSON', exact: true }).click()
  await expect(page.locator('.toast')).toContainText('JSON')

  await rowBtn.click()
  await page.getByRole('button', { name: 'Copiar como Markdown', exact: true }).click()
  await expect(page.locator('.toast')).toContainText('Markdown')

  await rowBtn.click()
  await page.getByRole('button', { name: 'Copiar como SQL INSERT', exact: true }).click()
  await expect(page.locator('.toast')).toContainText('SQL INSERT')

  const copied = await page.evaluate(() => (window as unknown as { __copied: string[] }).__copied)
  expect(copied).toHaveLength(3)
  const parsed = JSON.parse(copied[0])
  expect(parsed[0].Codigo).toBe('08001')
  expect(parsed[0].Precio).toBe('12,50')
  expect(copied[1]).toContain("O'Brien \\| A")
  expect(copied[2]).toContain("'08001'")
  expect(copied[2]).toContain("'O''Brien | A'")
  expect(copied[2]).toContain('12.5')
})

test('comparar dos archivos abiertos y lista de archivos recientes', async ({ page }) => {
  writeFileSync(delimited, 'Pedido;Ciudad;Importe\nPED-1;Madrid;100\nPED-2;Vigo;200\n')
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  await page.getByRole('dialog').getByRole('button', { name: 'Abrir archivo', exact: true }).click()
  await expect(page.locator('.recentlist')).toContainText('Separadores.dat')
  await expect(page.locator('.resultcount')).toHaveText('2 filas')

  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Comparar con otro archivo…', exact: true }).click()
  const dlg = page.getByRole('dialog')
  await dlg.getByLabel('Comparar con', { exact: true }).selectOption({ label: 'Pedidos.csv' })
  await dlg.getByRole('button', { name: 'Comparar', exact: true }).click()
  await expect(dlg.locator('.statsgrid')).toContainText('Añadidas')
  await expect(dlg.locator('.statsgrid')).toContainText('Modificadas')
  await dlg.getByRole('button', { name: 'Listo', exact: true }).click()
})

async function mockClipboard(page: import('@playwright/test').Page) {
  await page.evaluate(() => {
    const w = window as unknown as { __copied: string[] }
    w.__copied = []
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: {
        writeText: async (text: string) => {
          w.__copied.push(text)
        },
      },
    })
  })
  return () => page.evaluate(() => (window as unknown as { __copied: string[] }).__copied)
}

async function openTable(page: import('@playwright/test').Page, text: string) {
  writeFileSync(delimited, text)
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  await page.getByRole('dialog').getByRole('button', { name: 'Abrir archivo', exact: true }).click()
  await expect(page.locator('.recentlist')).toContainText('Separadores.dat')
}

test('el buscador conserva el foco y el cursor entre filtros sucesivos', async ({ page }) => {
  await openTable(page, 'Ciudad,Filas\nMadrid,1490\nVigo,1433\nToledo,1234\nBilbao,8888\n')
  const search = page.getByLabel('Buscar en la tabla')
  await search.click()
  for (const [key, count] of [['1', 3], ['4', 2], ['9', 1], ['Backspace', 2]] as const) {
    await page.keyboard.press(key)
    await expect(page.locator('.resultcount')).toHaveText(count + ' de 4 filas')
    await expect(search).toBeFocused()
  }
  await expect(search).toHaveValue('14')
  await page.keyboard.press('Home')
  await page.keyboard.press('m')
  await expect(page.locator('.resultcount')).toHaveText('0 de 4 filas')
  await expect(search).toBeFocused()
  await expect(search).toHaveValue('m14')
  expect(await search.evaluate((el: HTMLInputElement) => el.selectionStart)).toBe(1)
})

test('deshacer pendiente no interrumpe una búsqueda nueva', async ({ page }) => {
  await page.getByText('PED-34850', { exact: true }).dblclick()
  await page.getByLabel('Editar celda').fill('Editado')
  await page.keyboard.press('Enter')
  await expect(page.getByText('Editado', { exact: true })).toBeVisible()
  await page.evaluate(() => {
    const w = window as any
    const engine = w.engine
    w.engine = async (req: any) => {
      const result = await engine(req)
      if (req.action === 'history') await new Promise(resolve => { w.finishHistory = resolve })
      return result
    }
  })
  await page.getByTitle(/Deshacer/).click()
  await page.waitForFunction(() => !!(window as any).finishHistory)
  const search = page.getByLabel('Buscar en la tabla')
  await search.fill('PED-34850')
  await page.evaluate(() => (window as any).finishHistory())
  await expect(page.locator('.resultcount')).toHaveText('1 de 24.850 filas')
  await expect(search).toHaveValue('PED-34850')
  await expect(search).toBeFocused()
})

test('los buscadores de columnas, campos y comparación conservan el foco al filtrar', async ({ page }) => {
  await openTable(page, 'Pedido;Ciudad;Cliente;A;B;C;D;E;F\n1;Madrid;Ana;a;b;c;d;e;f\n')
  const type = async (field: import('@playwright/test').Locator, text: string) => {
    await field.click()
    await page.keyboard.type(text)
    await expect(field).toBeFocused()
    await expect(field).toHaveValue(text)
  }
  await page.getByTitle('Columnas', { exact: true }).click()
  await type(page.getByPlaceholder('Buscar columna…'), 'Ciu')
  await expect(page.locator('.colscroll label')).toHaveCount(1)
  await page.keyboard.press('Escape')
  await page.getByRole('button', { name: 'Opciones de fila 1' }).click()
  await page.getByRole('button', { name: 'Editar fila', exact: true }).click()
  const dialog = page.getByRole('dialog')
  await type(dialog.getByLabel('Buscar campo'), 'Clie')
  await expect(dialog.locator('textarea')).toHaveCount(1)
  await dialog.getByLabel('Cliente', { exact: true }).fill('')
  await type(dialog.getByLabel('Cliente', { exact: true }), '123')
  await dialog.getByRole('button', { name: 'Cancelar' }).click()
  await analysisDialog(page, 'Comparar con otro archivo…')
  await dialog.locator('summary').click()
  await type(dialog.getByLabel('Buscar columna de origen'), 'Ciu')
  await expect(dialog.locator('.pairmatrix select')).toHaveCount(1)
  await type(dialog.getByLabel('Tolerancia absoluta'), '0,05')
})

test('el editor SQL conserva el foco y la selección al ejecutar con el teclado', async ({ page }) => {
  const dialog = await analysisDialog(page, 'Consola SQL…')
  const editor = dialog.getByLabel('Editor SQL')
  await expect(editor).toHaveValue(/SELECT/)
  await editor.fill('SELECT * FROM pedidos LIMIT 2')
  await editor.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(7, 8))
  await page.keyboard.press('Control+Enter')
  await expect(dialog.locator('.grouptable tbody tr')).toHaveCount(2)
  await expect(editor).toBeFocused()
  expect(await editor.evaluate((el: HTMLTextAreaElement) => [el.selectionStart, el.selectionEnd])).toEqual([7, 8])
})

async function dispatchCopy(page: import('@playwright/test').Page) {
  return page.getByRole('grid').evaluate((grid) => {
    const clipboardData = new DataTransfer()
    grid.dispatchEvent(new ClipboardEvent('copy', { bubbles: true, cancelable: true, clipboardData }))
    return clipboardData.getData('text/plain')
  })
}

test('copia íntegra de celdas largas y de un rango fuera de pantalla', async ({ page }) => {
  const copied = await mockClipboard(page)
  // Use Chromium's real ClipboardItem and its deferred Blob, without writing
  // to the system clipboard. Other tests cover the writeText fallback.
  await page.evaluate(() => {
    navigator.clipboard.write = async ([item]) => {
      const blob = await item.getType('text/plain')
      await navigator.clipboard.writeText(await blob.text())
    }
  })
  const long = 'a'.repeat(5000) + '\tfin'
  const table = ['id,texto,valor', '1,"' + long + '",9007199254740993']
  for (let i = 2; i <= 1000; i++) table.push(i + ',fila,0')
  await openTable(page, table.join('\n'))
  await expect(page.locator('.resultcount')).toHaveText('1.000 filas')
  const row = page.locator('.tr').first()
  await row.locator('.td').nth(1).click()
  await page.keyboard.press('Shift+ArrowRight')
  await dispatchCopy(page)
  await expect.poll(copied).toEqual(['"' + long + '"\t9007199254740993'])
  await row.locator('.rowactions').click()
  await page.getByRole('button', { name: 'Copiar como JSON' }).click()
  await expect.poll(async () => (await copied()).length).toBe(2)
  expect(JSON.parse((await copied())[1])).toEqual([{ texto: long, valor: '9007199254740993' }])
  await row.locator('.rowactions').click()
  await page.getByRole('button', { name: 'Copiar como SQL INSERT' }).click()
  await expect.poll(async () => (await copied())[2]).toContain("'9007199254740993'")
  await row.locator('.td').first().click()
  await page.keyboard.press('Shift+End')
  await expect(page.locator('.selsummary')).toContainText('Suma 500.500')
  await expect(page.locator('.selsummary')).not.toContainText('parcial')
  await dispatchCopy(page)
  const ids = Array.from({ length: 1000 }, (_, i) => i + 1)
  await expect.poll(async () => (await copied())[3]).toBe(ids.join('\n'))
  await page.locator('.tr').last().locator('.rowactions').click()
  await page.getByRole('button', { name: 'Copiar como JSON' }).click()
  await expect.poll(async () => (await copied()).length).toBe(5)
  expect(JSON.parse((await copied())[4])).toEqual(ids.map((id) => ({ id })))
})

test('avisa antes de copiar una selección que supera el límite', async ({ page }) => {
  const copied = await mockClipboard(page)
  await page.locator('.tr .td').first().click()
  await page.keyboard.press('Shift+End')
  await expect(page.locator('.selsummary')).toContainText('parcial')
  expect(await dispatchCopy(page)).toBe('')
  await expect(page.getByRole('alert')).toContainText('5.000 celdas')
  expect(await copied()).toEqual([])
})

test('copia JSON sin colisiones de cabecera y con identificadores exactos', async ({ page }) => {
  const copied = await mockClipboard(page)
  await openTable(page, 'id,id,id (2),__proto__\n1,2,3,9007199254740993\n')
  await page.locator('.rowactions').first().click()
  await page.getByRole('button', { name: 'Copiar como JSON' }).click()
  await expect.poll(async () => (await copied()).length).toBe(1)
  expect(JSON.parse((await copied())[0])).toEqual([
    { id: 1, 'id (3)': 2, 'id (2)': 3, ['__proto__']: '9007199254740993' },
  ])
})

test('selección del objeto JSON completo y exportación TSV explícita', async ({ page }) => {
  writeFileSync(delimited, '{"id":1,"productos":[{"x":3}],"moneda":"EUR"}')
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Formato', { exact: true }).selectOption('json_root')
  await expect(dialog.locator('table')).toContainText('moneda')
  await dialog.getByRole('button', { name: 'Abrir archivo', exact: true }).click()
  await expect(page.locator('.tr').first()).toContainText('EUR')
  await expect(page.locator('.tr').first()).toContainText('[{"x":3}]')
  await page.getByRole('button', { name: 'Guardar como', exact: true }).click()
  const format = dialog.getByLabel('Formato', { exact: true })
  await format.selectOption('tsv')
  await expect(format).toHaveValue('tsv')
})

test('al pulsar un grupo se respeta la distinción entre mayúsculas y minúsculas', async ({ page }) => {
  await openTable(page, 'clave,importe\nALFA,3\nalfa,5\nALFA,9\n')
  const filters = page.getByRole('dialog')
  await page.getByRole('button', { name: 'Filtros', exact: true }).click()
  await filters.getByLabel('Columna', { exact: true }).selectOption({ label: 'importe' })
  await filters.getByLabel('Valor', { exact: true }).fill('3')
  await filters.getByText('Añadir grupo').click()
  await filters.getByLabel('Combinar grupos').selectOption('any')
  await filters.getByLabel('Columna', { exact: true }).nth(1).selectOption({ label: 'importe' })
  await filters.getByLabel('Valor', { exact: true }).nth(1).fill('5')
  await filters.getByText('Aplicar filtros').click()
  await expect(page.locator('.resultcount')).toHaveText('2 de 3 filas')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Agrupar por…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Agrupar por', { exact: true }).selectOption({ label: 'clave' })
  await dialog.getByRole('button', { name: 'Calcular', exact: true }).click()
  await dialog.getByRole('button', { name: 'Exportar CSV' }).click()
  const rows = await page.evaluate(() => (window as any).__groupRows)
  expect(
    rows
      .slice(1)
      .map((row: string[]) => row.slice(0, 2))
      .sort(),
  ).toEqual([
    ['ALFA', '1'],
    ['alfa', '1'],
  ])
  await dialog.locator('.grouptable tbody tr', { hasText: /ALFA/ }).click()
  await expect(page.locator('.resultcount')).toHaveText('1 de 3 filas')
  await expect(page.locator('.tr').first()).toContainText('ALFA')
})

test('el TSV del comparador solo contiene las muestras del tipo elegido', async ({ page }) => {
  const copied = await mockClipboard(page)
  await openTable(page, 'Pedido;Ciudad\nPED-1;Vigo\nPED-2;Sevilla\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Comparar con otro archivo…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Comparar con', { exact: true }).selectOption({ label: 'Pedidos.csv' })
  await dialog.getByRole('button', { name: 'Comparar', exact: true }).click()
  await dialog.locator('.difffilters').getByText('Modificadas').click()
  await expect(dialog.locator('tbody tr')).toHaveCount(2)
  await dialog.getByRole('button', { name: 'Copiar TSV' }).click()
  await expect.poll(async () => (await copied()).length).toBe(1)
  const lines = (await copied())[0].split('\n')
  expect(lines[0]).toBe('Tipo\tClave\tColumna\tAntes\tDespués')
  expect(lines.slice(1).every((line) => line.split('\t').length === 5)).toBe(true)
  expect(lines.length).toBeGreaterThanOrEqual(3)
  expect(lines.slice(1).every((line) => line.startsWith('Modificada\t'))).toBe(true)
})

test('la vista temporal de duplicados permite recuperar la búsqueda y refinarla', async ({ page }) => {
  await openTable(page, 'clave,color\nA,rojo\nA,rojo2\nB,rojounico\nC,azul\n')
  const search = page.getByLabel('Buscar en la tabla')
  await search.fill('rojo')
  await expect(page.locator('.resultcount')).toHaveText('3 de 4 filas')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Buscar duplicados…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('button', { name: 'Ninguna', exact: true }).click()
  await dialog.locator('.dupcols label', { hasText: 'clave' }).click()
  await dialog.getByRole('button', { name: 'Analizar', exact: true }).click()
  await dialog.getByRole('button', { name: 'Ver duplicados en tabla' }).click()
  await expect(page.locator('.resultcount')).toHaveText('2 de 4 filas')
  await page.getByTitle('Volver a la vista anterior').click()
  await expect(page.locator('.resultcount')).toHaveText('3 de 4 filas')
  await search.fill('rojounico')
  await expect(page.locator('.resultcount')).toHaveText('1 de 4 filas')
  await expect(page.locator('.tr').first()).toContainText('rojounico')
})

async function compareOrders(page: import('@playwright/test').Page) {
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Comparar con otro archivo…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Comparar con', { exact: true }).selectOption({ label: 'Pedidos.csv' })
  await dialog.getByLabel('Emparejar por', { exact: true }).selectOption({ label: 'Pedido' })
  return dialog
}

test('elegir clave manual ignora una detección tardía', async ({ page }) => {
  await openTable(page, 'Pedido;Ciudad\nPED-34850;Vigo\n')
  await page.evaluate(() => {
    const w = window as any
    const engine = w.engine
    w.engine = (req: any) => req.action === 'detect_diff_key'
      ? new Promise(resolve => { w.endDetection = () => resolve({ data: 0 }) })
      : engine(req)
  })
  const d = await analysisDialog(page, 'Comparar con otro archivo…')
  await d.getByRole('button', { name: 'Elegir manualmente' }).click()
  const key = d.getByLabel('Emparejar por', { exact: true })
  await key.selectOption({ label: 'Ciudad' })
  await page.evaluate(() => (window as any).endDetection())
  await expect(d).toContainText('Clave manual · Ciudad')
  await expect(key).toHaveValue('1')
})

test('el modo en disco pagina, filtra fuera de la muestra y exporta el ámbito seleccionado', async ({
  page,
}) => {
  const copied = await mockClipboard(page)
  await openTable(page, 'Pedido;Ciudad\nPED-34850;CAMBIADA\nZZZ;Madrid\n')
  const dialog = await compareOrders(page)
  const mode = dialog.getByLabel('Modo de comparación')
  await expect(mode).toHaveValue('quick')
  await mode.selectOption('disk')
  await dialog.getByRole('button', { name: 'Comparar', exact: true }).click()
  const pager = dialog.locator('.diffpager')
  await expect(pager).toContainText('1–100 de 24.851')
  await expect(dialog.locator('tbody tr')).toHaveCount(100)
  await dialog.getByRole('button', { name: 'Página siguiente' }).click()
  await expect(pager).toContainText('101–200')
  await dialog.getByLabel('Página de diferencias').fill('249')
  await dialog.getByRole('button', { name: 'Ir', exact: true }).click()
  await expect(pager).toContainText('24.801–24.851')
  await expect(dialog.locator('tbody tr').last()).toContainText('ZZZ')
  await dialog.getByRole('button', { name: 'Exportar todo a TSV' }).click()
  await expect(dialog.getByRole('status')).toContainText('24.851 diferencias')
  await expect.poll(() => page.evaluate(() => (window as any).__diffSave.filter)).toBe('all')
  await dialog.locator('.difffilters').getByText('Eliminadas').click()
  await expect(pager).toContainText('1–1 de 1')
  await dialog.getByRole('button', { name: 'Copiar página TSV' }).click()
  await expect.poll(async () => (await copied())[0]).toContain('Tipo\tClave\tColumna\tAntes\tDespués')
  await expect.poll(async () => (await copied())[0]).toContain('Eliminada\tZZZ')
  await dialog.getByRole('button', { name: 'Exportar filtro a TSV' }).click()
  await expect.poll(() => page.evaluate(() => (window as any).__diffSave.filter)).toBe('removed')
  await dialog.locator('.difffilters').getByText('Modificadas').click()
  await expect(dialog.locator('tbody')).toContainText('CAMBIADA')
  await dialog.getByRole('button', { name: 'Listo' }).click()
  await expect(dialog).toHaveCount(0)
})

test('elige el modo en disco automáticamente por encima de 200.000 filas', async ({ page }) => {
  await openTable(page, 'Pedido;Ciudad\n' + 'ZZZ;Vigo\n'.repeat(200001))
  await expect(page.locator('.resultcount')).toHaveText('200.001 filas')
  const dialog = await compareOrders(page)
  await expect(dialog.getByLabel('Modo de comparación')).toHaveValue('disk')
  await dialog.getByRole('button', { name: 'Comparar', exact: true }).click()
  await expect(dialog.locator('.statsgrid')).toContainText('200.001', { timeout: 15000 })
  await dialog.locator('.difffilters').getByText('Eliminadas').click()
  await expect(dialog.locator('.diffpager')).toContainText('1–100 de 200.001')
  await dialog.getByLabel('Página de diferencias').fill('2001')
  await dialog.getByRole('button', { name: 'Ir', exact: true }).click()
  await expect(dialog.locator('tbody tr')).toHaveCount(1)
  await expect(dialog.locator('tbody')).toContainText('ZZZ (#200001)')
  await page.setViewportSize({ width: 840, height: 600 })
  await expect(dialog.getByRole('button', { name: 'Listo' })).toBeInViewport()
  await expect(dialog.locator('tbody tr')).toBeInViewport()
  await page.screenshot({ path: '.build/diff-disk.png' })
})

test('la clave repetida ofrece una alternativa verificada y separa los campos comparados', async ({
  page,
}) => {
  const other = process.cwd() + '/.build/Cambios.csv'
  try {
    await openTable(page, 'Pedido;Cliente;Ciudad;Importe\n1;A;M;1\n2;A;M;2\n3;B;V;3\n4;B;V;4\n')
    writeFileSync(other, 'Pedido;Cliente;Ciudad;Importe\n1;A;S;1\n2;A;M;2\n3;C;V;3\n4;B;V;5\n')
    await page.evaluate((path) => {
      const host = (window as any).__TAURI_INTERNALS__
      const invoke = host.invoke
      host.invoke = (method: string, args: any) =>
        method === 'pick' ? Promise.resolve([path]) : invoke(method, args)
    }, other)
    await page.getByRole('button', { name: 'Analizar', exact: true }).click()
    await page.getByRole('button', { name: 'Comparar con otro archivo…' }).click()
    const dialog = page.getByRole('dialog')
    await dialog.getByRole('button', { name: 'Abrir otro archivo…' }).click()
    await expect(dialog.getByLabel('Comparar con').locator('option:checked')).toHaveText('Cambios.csv')
    await expect(dialog.getByLabel('Emparejar por', { exact: true })).toHaveValue('0')
    await dialog.getByLabel('Emparejar por', { exact: true }).selectOption('')
    await dialog.locator('summary').click()
    await dialog.getByLabel('Clave Cliente').check()
    await dialog.getByLabel('Clave Ciudad').check()
    await dialog.getByRole('button', { name: 'Comparar', exact: true }).click()
    await expect(dialog.getByRole('alert')).toContainText('se repite')
    await expect(dialog.locator('.statsgrid')).toHaveCount(0)
    await dialog.getByRole('button', { name: 'Comparar por Pedido' }).click()
    await expect(dialog.locator('.statcard b')).toHaveText(['0', '0', '3', '1'])
    await dialog.getByRole('button', { name: 'Exportar todo a CSV' }).click()
    await expect.poll(() => page.evaluate(() => (window as any).__diffSave?.csv)).toBe(true)
    await dialog.getByRole('button', { name: 'Cambiar configuración' }).click()
    await dialog.getByLabel('Modo de comparación').selectOption('disk')
    await dialog.locator('summary').click()
    await dialog.getByText('Desmarcar comparaciones').click()
    await dialog.getByLabel('Comparar Cliente').check()
    await dialog.getByLabel('Comparar Ciudad').check()
    await dialog.getByRole('button', { name: 'Comparar', exact: true }).click()
    await expect(dialog.locator('.statcard b')).toHaveText(['0', '0', '2', '2'])
    await expect(dialog.locator('tbody tr')).toHaveCount(2)
  } finally {
    rmSync(other, { force: true })
  }
})

test('diff avanzado permite emparejar, excluir y recuperar una configuración local', async ({ page }) => {
  await openTable(page, 'Pedido;Lugar;Ignorada\nPED-34850;Ficticia;X\n')
  const dialog = await compareOrders(page)
  await dialog.getByLabel('Modo de comparación').selectOption('disk')
  await dialog.locator('summary').click()
  const option = await dialog
    .getByLabel('Emparejar Lugar')
    .locator('option')
    .filter({ hasText: 'Ciudad' })
    .getAttribute('value')
  await dialog.getByLabel('Emparejar Lugar').selectOption(option!)
  await dialog.getByLabel('Clave Lugar').check()
  await dialog.getByLabel('Ignorar acentos').check()
  await dialog.getByLabel('Tolerancia absoluta').fill('0,05')
  await dialog.getByLabel('Nombre de configuración').fill('Cruce local')
  await dialog.getByRole('button', { name: 'Guardar', exact: true }).click()
  await dialog.getByRole('button', { name: 'Excluir todas' }).click()
  await dialog.getByLabel('Configuraciones de comparación').selectOption({ label: 'Cruce local' })
  await expect(dialog.getByLabel('Clave Lugar')).toBeChecked()
  await expect(dialog.getByLabel('Tolerancia absoluta')).toHaveValue('0,05')
  await dialog.getByLabel('Clave Lugar').uncheck()
  await dialog.getByRole('button', { name: 'Comparar', exact: true }).click()
  await dialog.locator('.difffilters').getByText('Modificadas').click()
  await expect(dialog.locator('.oldvalue')).toContainText('Ficticia')
  await expect(dialog.locator('.newvalue')).toContainText('Ciudad')
  await dialog.getByRole('button', { name: 'Ver fila', exact: true }).click()
  await expect(dialog.locator('.pairline')).toHaveCount(2)
  await dialog.getByRole('button', { name: /Guardar plan de conciliación/ }).click()
  await expect.poll(() => page.evaluate(() => (window as any).__diffSave.patch)).toBe(true)
  await page.screenshot({ path: '.build/compare-advanced.png' })
})

test('comparación visual resalta tramos, lista columnas excluidas y salta a la fila', async ({ page }) => {
  await openTable(page, 'Pedido;Ciudad;Importe\nPED-34850;Madriz;100\n')
  const dialog = await compareOrders(page)
  await dialog.locator('summary').click()
  await dialog.getByLabel('Emparejar Importe').selectOption('-1')
  await dialog.getByRole('button', { name: 'Comparar', exact: true }).click()
  await expect(dialog).toContainText('Excluidas: Importe.')
  await dialog.locator('.difffilters').getByText('Modificadas').click()
  await expect(dialog.locator('del.diffdel')).toHaveText('z')
  await expect(dialog.locator('ins.diffins')).toHaveText('d')
  await dialog.getByRole('button', { name: 'B 1', exact: true }).click()
  await expect(dialog).toHaveCount(0)
  await expect(page.locator('.filename h1')).toHaveText('Pedidos.csv')
  await expect(page.locator('.statusbar')).toContainText('Fila 1')
})

test('JOIN previsualiza coincidencias y envía las opciones al guardar', async ({ page }) => {
  await openTable(page, 'Pedido;Nota\nPED-34850;VIP\nNO-EXISTE;Otro\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Combinar (JOIN)…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Unir con').selectOption({ label: 'Pedidos.csv' })
  await dialog.getByLabel('Tipo de JOIN').selectOption('left')
  await dialog.getByRole('button', { name: 'Vista previa', exact: true }).click()
  await expect(dialog.locator('.statcard').nth(0)).toContainText('2')
  await expect(dialog.locator('.statcard').nth(1)).toContainText('1')
  await expect(dialog.locator('.statcard').nth(2)).toContainText('1')
  await expect(dialog.locator('.previewtable tbody')).toContainText('PED-34850')
  await dialog.getByLabel('Abrir resultado en una pestaña nueva').uncheck()
  await dialog.getByRole('button', { name: 'Guardar JOIN…' }).click()
  await expect.poll(() => page.evaluate(() => (window as any).__joinSave?.options?.kind)).toBe('left')
  await expect(dialog).toContainText('Union_JOIN.csv')
})

test('unir archivos muestra columnas omitidas en intersección y guarda con opciones', async ({
  page,
}) => {
  await openTable(page, 'Pedido;Ciudad;ExtraLocal\nPED-34850;Madrid;X\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Unir archivos…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Modo de columnas').selectOption('intersection')
  await dialog.getByLabel('Columna de archivo origen').fill('_origen')
  await dialog.getByLabel('Eliminar filas duplicadas exactas').check()
  await dialog.getByRole('button', { name: 'Vista previa', exact: true }).click()
  await expect(dialog).toContainText('Columnas omitidas')
  await expect(dialog).toContainText('ExtraLocal')
  await expect(dialog.locator('.previewtable thead')).toContainText('_origen')
  await dialog.getByLabel('Abrir resultado en una pestaña nueva').uncheck()
  await dialog.getByRole('button', { name: 'Guardar unión…' }).click()
  await expect.poll(() => page.evaluate(() => (window as any).__concatSave?.options?.mode)).toBe(
    'intersection',
  )
  await expect(dialog).toContainText('Union.csv')
})

test('dividir archivo previsualiza por columna y por filas antes de guardar', async ({ page }) => {
  await openTable(page, 'Grupo;Valor\nMadrid;1\nVigo;2\nMadrid;3\nSevilla;4\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Dividir archivo…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Criterio de división').selectOption('by_column')
  await dialog.getByRole('button', { name: 'Vista previa', exact: true }).click()
  await expect(dialog.locator('.statcard').first()).toContainText('3')
  await expect(dialog.locator('tbody')).toContainText('Madrid')
  await dialog.getByLabel('Criterio de división').selectOption('by_rows')
  await dialog.getByLabel('Filas por archivo').fill('2')
  await dialog.getByRole('button', { name: 'Vista previa', exact: true }).click()
  await expect(dialog.locator('.statcard').first()).toContainText('2')
  await dialog.getByRole('button', { name: 'Elegir carpeta y dividir…' }).click()
  await expect.poll(() => page.evaluate(() => (window as any).__splitSave?.options?.mode)).toBe(
    'by_rows',
  )
  await expect(dialog).toContainText('/tmp/salida')
})

test('auditoría de calidad perfila anomalías, salta a la fila y exporta', async ({ page }) => {
  await openTable(page, 'Id;Email;Nota\n1;ok@ejemplo.com;bien\n2;malo;" con espacio "\n3;;\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Auditoría y calidad…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('button', { name: 'Analizar calidad' }).click()
  await expect(dialog.locator('.healthcard')).toContainText('/ 100')
  await expect(dialog.locator('.audittable')).toContainText('1 espacios')
  await dialog.getByRole('button', { name: 'Exportar CSV' }).click()
  await expect.poll(() => page.evaluate(() => (window as any).__auditSave?.format)).toBe('csv')
  await expect(dialog).toContainText('Auditoria_Calidad.csv')
  await dialog.getByRole('button', { name: 'Ejemplos' }).first().click()
  await dialog.getByRole('button', { name: 'Fila 2' }).first().click()
  await expect(dialog).toHaveCount(0)
  await expect(page.locator('.tr').nth(1).locator('[aria-selected="true"]')).toBeVisible()
})

test('reglas de validación detectan incidencias, guardan perfil y exportan', async ({ page }) => {
  await openTable(page, 'Estado;Importe\nOK;10\nBAD;20\n;30\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Auditoría y calidad…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('tab', { name: 'Reglas de validación' }).click()
  await dialog.getByLabel('Regla 1', { exact: true }).selectOption('allowed_values')
  await dialog.getByLabel('Valores regla 1').fill('OK|PENDIENTE')
  await dialog.getByLabel('Nombre del perfil').fill('Control estado')
  await expect(dialog.getByLabel('Nombre del perfil')).toBeFocused()
  await dialog.getByRole('button', { name: 'Guardar perfil' }).click()
  await expect(dialog).toContainText('Perfil guardado')
  await dialog.getByRole('button', { name: 'Validar datos' }).click()
  await expect(dialog.locator('.statcard').nth(1)).toContainText('1')
  await dialog.getByRole('button', { name: 'Exportar incidencias JSON' }).click()
  await expect.poll(() => page.evaluate(() => (window as any).__validationSave?.format)).toBe('json')
  await expect(dialog).toContainText('Incidencias_Validacion.json')
})

test('fórmula crea columna calculada con vista previa y deshacer atómico', async ({ page }) => {
  await openTable(page, 'Precio;Cantidad\n10.5;2\n20;3\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Fórmulas y columnas…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Expresión de fórmula').fill('[Precio] * [Cantidad]')
  await expect(dialog.getByLabel('Expresión de fórmula')).toBeFocused()
  await dialog.getByLabel('Nombre de la nueva columna').fill('Total')
  await dialog.getByRole('button', { name: 'Vista previa', exact: true }).click()
  await expect(dialog.locator('.previewtable tbody')).toContainText('21')
  await expect(dialog.locator('.previewtable tbody')).toContainText('60')
  await dialog.getByRole('button', { name: 'Aplicar fórmula' }).click()
  await expect(dialog).toHaveCount(0)
  await expect(page.locator('.thead')).toContainText('Total')
  await expect(page.locator('.tr').first()).toContainText('21')
  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.thead')).not.toContainText('Total')
})

test('dividir columna y rellenar huecos funcionan desde Fórmulas y columnas', async ({ page }) => {
  await openTable(page, 'Nombre;Grupo\nAna Pérez;A\nLuis Gómez;\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Fórmulas y columnas…' }).click()
  let dialog = page.getByRole('dialog')
  await dialog.getByRole('tab', { name: 'Dividir columna' }).click()
  await dialog.getByLabel('Prefijo de columnas').fill('N')
  await dialog.getByRole('button', { name: 'Vista previa', exact: true }).click()
  await expect(dialog.locator('.previewtable thead')).toContainText('N_1')
  await dialog.getByRole('button', { name: 'Dividir columna', exact: true }).click()
  await expect(dialog).toHaveCount(0)
  await expect(page.locator('.thead')).toContainText('N_1')
  await expect(page.locator('.thead')).toContainText('N_2')

  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Fórmulas y columnas…' }).click()
  dialog = page.getByRole('dialog')
  await dialog.getByRole('tab', { name: 'Rellenar huecos' }).click()
  await dialog.getByLabel('Columna a rellenar').selectOption({ label: 'Grupo' })
  await dialog.getByRole('button', { name: 'Rellenar huecos', exact: true }).click()
  await expect(dialog).toHaveCount(0)
  await expect(page.locator('.tr').nth(1)).toContainText('A')
})

test('receta multi-paso valida, ejecuta y se deshace en un solo clic', async ({ page }) => {
  await openTable(page, 'Nombre;Precio\n"  ana  ";10\nluis;20\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Automatización y recetas…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Nombre de la receta').fill('Mi receta')
  await dialog.getByRole('button', { name: 'Añadir paso' }).click()
  await dialog.getByLabel('Tipo de paso a añadir').selectOption('formula')
  await dialog.getByRole('button', { name: 'Añadir paso' }).click()
  await dialog.getByLabel('Expresión paso 2').fill('[Precio] * 2')
  await dialog.getByLabel('Nueva columna paso 2').fill('Doble')
  await dialog.getByRole('button', { name: 'Guardar', exact: true }).click()
  await expect(dialog).toContainText('Receta guardada')
  await dialog.getByRole('button', { name: 'Validar receta' }).click()
  await expect(dialog).toContainText('Receta válida (2 pasos)')
  await dialog.getByRole('button', { name: 'Ejecutar en archivo actual' }).click()
  await expect(dialog).toContainText('Transformadas')
  await dialog.getByRole('button', { name: 'Cerrar', exact: true }).last().click()
  await expect(page.locator('.thead')).toContainText('Doble')
  await expect(page.locator('.tr').first()).toContainText('20')
  await page.getByTitle(/Deshacer/).click()
  await expect(page.locator('.thead')).not.toContainText('Doble')
})

test('receta exporta JSON y ejecuta lote sobre archivos abiertos', async ({ page }) => {
  await openTable(page, 'Nombre;Precio\nana;10\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Automatización y recetas…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('button', { name: 'Añadir paso' }).click()
  await dialog.getByRole('button', { name: 'Exportar JSON…' }).click()
  await expect(dialog).toContainText('/tmp/receta.json')
  await dialog.getByRole('tab', { name: 'Ejecutar en lote' }).click()
  await dialog.getByRole('button', { name: /Usar archivos abiertos/ }).click()
  await dialog.getByRole('button', { name: 'Elegir carpeta y ejecutar lote…' }).click()
  await expect(dialog).toContainText('Separadores_procesado.csv')
  await expect(dialog).toContainText('1 OK, 0 con error')
})

test('tabla dinámica 2D calcula totales, exporta CSV y filtra al hacer clic', async ({ page }) => {
  await openTable(page, 'Ciudad;Estado;Importe\nMadrid;OK;100\nMadrid;Pendiente;50\nVigo;OK;200\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Tablas dinámicas y gráficos…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Columna de columnas').selectOption({ label: 'Estado' })
  await dialog.getByLabel('Agregación').selectOption('sum')
  await dialog.getByLabel('Columna de valores').selectOption({ label: 'Importe' })
  await dialog.getByRole('button', { name: 'Calcular tabla' }).click()
  await expect(dialog.locator('.pivottable tfoot')).toContainText('350')
  await dialog.getByRole('button', { name: 'Exportar CSV' }).click()
  await expect(dialog).toContainText('Tabla_Dinamica.csv')
  await dialog.locator('.pivottable tbody button').first().click()
  await expect(dialog).toHaveCount(0)
  await expect(page.locator('.resultcount')).toContainText('de 3 filas')
})

test('gráficos SVG dibujan barras, histograma y dispersión con exportación SVG', async ({ page }) => {
  await openTable(page, 'Cat;X;Y\nA;1;2\nB;2;4\nC;3;6\nD;4;8\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Tablas dinámicas y gráficos…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('tab', { name: 'Gráficos' }).click()
  await dialog.getByRole('button', { name: 'Generar gráfico' }).click()
  await expect(dialog.locator('svg.chartsvg rect').first()).toBeVisible()
  await dialog.getByRole('button', { name: 'Exportar SVG…' }).click()
  await expect(dialog).toContainText('/tmp/Grafico_bar.svg')
  await dialog.getByLabel('Tipo de gráfico').selectOption('scatter')
  await dialog.getByLabel('Eje X').selectOption({ label: 'X' })
  await dialog.getByLabel('Eje Y').selectOption({ label: 'Y' })
  await dialog.getByRole('button', { name: 'Generar gráfico' }).click()
  await expect(dialog).toContainText('1.000')
})

test('consola SQL ejecuta GROUP BY / ORDER BY, exporta y guarda historial', async ({ page }) => {
  await openTable(page, 'Ciudad;Importe\nMadrid;100\nMadrid;50\nVigo;200\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Consola SQL…' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog.getByLabel('Tablas disponibles')).toContainText('separadores')
  const editor = dialog.getByLabel('Editor SQL')
  await editor.fill(
    'SELECT Ciudad, SUM(Importe) AS total FROM separadores GROUP BY Ciudad ORDER BY total DESC',
  )
  await dialog.getByRole('button', { name: 'Ejecutar', exact: true }).click()
  await expect(dialog.locator('.grouptable tbody tr')).toHaveCount(2)
  await expect(dialog.locator('.grouptable tbody tr').first()).toContainText('Vigo')
  await expect(dialog.locator('.grouptable tbody tr').first()).toContainText('200')
  await dialog.getByRole('button', { name: 'Exportar CSV' }).click()
  await expect(dialog).toContainText('/tmp/Resultado_SQL.csv')
  await dialog.getByRole('button', { name: 'Exportar JSON' }).click()
  await expect(dialog).toContainText('/tmp/Resultado_SQL.json')
  await expect(dialog.getByLabel('Historial SQL')).toBeVisible()
})

test('consola SQL permite JOIN entre dos pestañas abiertas', async ({ page }) => {
  await openTable(page, 'Pedido;Nota\nPED-34850;VIP\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Consola SQL…' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog.getByLabel('Tablas disponibles')).toContainText('pedidos')
  await dialog
    .getByLabel('Editor SQL')
    .fill(
      'SELECT s.Pedido, s.Nota, p.Ciudad FROM separadores s INNER JOIN pedidos p ON s.Pedido = p.Pedido',
    )
  await dialog.getByRole('button', { name: 'Ejecutar', exact: true }).click()
  await expect(dialog.locator('.grouptable tbody tr')).toHaveCount(1)
  await expect(dialog.locator('.grouptable tbody tr').first()).toContainText('VIP')
  await expect(dialog.locator('.grouptable tbody tr').first()).toContainText('Madrid')
})

test('consola SQL pagina resultados y receta permite escribir comas en deduplicar', async ({
  page,
}) => {
  // SQL client pagination over 120 rows (page size 100 -> 100 then 20).
  const rows = Array.from({ length: 120 }, (_, i) => `${i + 1};C${i % 3}`).join('\n')
  await openTable(page, `Id;Grupo\n${rows}\n`)
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Consola SQL…' }).click()
  const sqlDlg = page.getByRole('dialog')
  await sqlDlg.getByLabel('Editor SQL').fill('SELECT * FROM separadores')
  await sqlDlg.getByRole('button', { name: 'Ejecutar', exact: true }).click()
  await expect(sqlDlg.locator('.grouptable tbody tr')).toHaveCount(100)
  await sqlDlg.getByRole('button', { name: 'Siguiente', exact: true }).click()
  await expect(sqlDlg.locator('.grouptable tbody tr')).toHaveCount(20)
  await sqlDlg.getByRole('button', { name: 'Cerrar', exact: true }).last().click()

  // Typing comma and space in RecipeDialog deduplicate input must not strip keystrokes.
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Automatización y recetas…' }).click()
  const recDlg = page.getByRole('dialog')
  await recDlg.getByLabel('Tipo de paso a añadir').selectOption('deduplicate')
  await recDlg.getByRole('button', { name: 'Añadir paso' }).click()
  const colsInput = recDlg.getByPlaceholder('Columnas clave separadas por coma')
  await colsInput.fill('Id, Grupo')
  await expect(colsInput).toHaveValue('Id, Grupo')
})

test('un reemplazo inmediato cancela la vista previa pendiente', async ({ page }) => {
  await page.getByRole('button', { name: 'Reemplazar', exact: true }).click()
  const dialog = page.getByRole('dialog')
  await page.evaluate(() => {
    const w = window as any
    const engine = w.engine
    w.replaceModes = []
    w.engine = async (request: any) => {
      if (request.action === 'replace') {
        w.replaceModes.push(request.options.dryRun)
        if (!request.options.dryRun) await new Promise((resolve) => setTimeout(resolve, 350))
      }
      return engine(request)
    }
  })
  await dialog.getByLabel('Reemplazar por', { exact: true }).fill('En reparto')
  await dialog.getByLabel('Buscar', { exact: true }).evaluate((input) => {
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!
    set.call(input, 'En tránsito')
    input.dispatchEvent(new Event('input', { bubbles: true }))
  })
  await dialog.getByRole('button', { name: 'Reemplazar todo' }).click()
  await expect(page.locator('.toast')).toContainText('Reemplazadas')
  expect(await page.evaluate(() => (window as any).replaceModes)).toEqual([false])
})

test('cancelar la apertura conserva la pestaña activa', async ({ page }) => {
  writeFileSync(delimited, 'id;v\n1;sample\n')
  await page.evaluate(() => {
    const w = window as any
    const engine = w.engine
    let cancel: () => void
    w.engine = (request: any) => {
      if (request.action === 'open')
        return new Promise((resolve) => {
          cancel = () => resolve({ error: 'Apertura cancelada.' })
        })
      if (request.action === 'cancel_opening') cancel()
      return engine(request)
    }
  })
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  await page.getByRole('dialog').getByRole('button', { name: 'Abrir archivo', exact: true }).click()
  await page.getByRole('button', { name: 'Cancelar apertura', exact: true }).click()
  await expect(page.getByRole('alert')).toContainText('Apertura cancelada')
  await expect(page.getByText('PED-34850', { exact: true })).toBeVisible()
})

test('cancelar la exportación SVG permite cerrar el diálogo', async ({ page }) => {
  await openTable(page, 'Cat;X\nA;1\nB;2\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Tablas dinámicas y gráficos…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('tab', { name: 'Gráficos' }).click()
  await dialog.getByRole('button', { name: 'Generar gráfico' }).click()
  await page.evaluate(() => {
    const api = (window as any).__TAURI_INTERNALS__
    const invoke = api.invoke
    let end: () => void
    api.invoke = (method: string, args: any) => {
      if (method === 'export_chart_svg')
        return new Promise((resolve) => {
          end = () => resolve(null)
        })
      if (args?.request?.action === 'cancel') end()
      return invoke(method, args)
    }
  })
  await dialog.getByRole('button', { name: 'Exportar SVG…' }).click()
  await dialog.locator('footer').getByRole('button', { name: 'Cancelar' }).click()
  await dialog.locator('footer').getByRole('button', { name: 'Cerrar' }).click()
  await expect(dialog).toHaveCount(0)
})

test('fase 4 · pegar TSV conserva comillas, tabulaciones y saltos al deshacer y rehacer', async ({
  page,
}) => {
  await openTable(page, 'a,b,c\n"uno\tdos","dice ""hola""\nfin",x\nantiguo,otro,y\n')
  const rows = page.locator('.tr')
  await rows.first().locator('.td').first().click()
  await page.keyboard.press('Shift+ArrowRight')
  const text = await dispatchCopy(page)
  expect(text).toBe('"uno\tdos"\t"dice ""hola""\nfin"')
  await rows.nth(1).locator('.td').first().click()
  await page.getByRole('grid').evaluate((grid, raw) => {
    const clipboardData = new DataTransfer()
    clipboardData.setData('text/plain', raw + '\r\n')
    grid.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true }))
  }, text)
  const cells = rows.nth(1).locator('.td')
  await expect(cells.nth(1)).toHaveText('dice "hola" fin')
  await cells.first().click()
  await page.keyboard.press('Shift+ArrowRight')
  expect(await dispatchCopy(page)).toBe(text)
  await page.getByTitle(/Deshacer/).click()
  await expect(cells.first()).toHaveText('antiguo')
  await expect(cells.nth(1)).toHaveText('otro')
  await page.getByTitle(/Rehacer/).click()
  await expect(cells.nth(1)).toHaveText('dice "hola" fin')
})

test('fase 4 · el menú de otra fila copia sus columnas visibles', async ({ page }) => {
  const copied = await mockClipboard(page)
  await openTable(page, 'a,b,c\nuno,dos,tres\ncuatro,cinco,seis\n')
  await page.locator('.tr').first().locator('.td').first().click()
  await page.keyboard.press('Shift+ArrowRight')
  await page.locator('.tr').nth(1).locator('.rowactions').click()
  await page.getByRole('button', { name: 'Copiar como JSON' }).click()
  await expect.poll(async () => (await copied()).length).toBe(1)
  expect(JSON.parse((await copied())[0])).toEqual([{ a: 'cuatro', b: 'cinco', c: 'seis' }])
})

test('fase 4 · agrupar avisa si se deniega el portapapeles', async ({ page }) => {
  await mockClipboard(page)
  await page.evaluate(() => {
    navigator.clipboard.writeText = async () => {
      throw new Error('denegado')
    }
  })
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Agrupar por…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('button', { name: 'Calcular', exact: true }).click()
  await dialog.getByRole('button', { name: 'Copiar TSV' }).click()
  await expect(dialog.getByRole('alert')).toContainText('portapapeles')
})

test('fase 4 · una celda con tabulador se pega sin ocupar la siguiente', async ({ page }) => {
  await openTable(page, 'a,b,c\n"uno\tdos",tres,x\nantiguo,otro,y\n')
  const rows = page.locator('.tr')
  await rows.first().locator('.td').first().click()
  const text = await dispatchCopy(page)
  const cells = rows.nth(1).locator('.td')
  await cells.first().click()
  await page.getByRole('grid').evaluate((grid, raw) => {
    const clipboardData = new DataTransfer()
    clipboardData.setData('text/plain', raw)
    grid.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true }))
  }, text)
  await expect(cells.first()).toHaveText('uno dos')
  await expect(cells.nth(1)).toHaveText('otro')
})

async function analysisDialog(page: import('@playwright/test').Page, name: string) {
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name, exact: true }).click()
  return page.getByRole('dialog')
}

test('fase 5 · redimensionar no arrastra ni sigue cambiando al cancelar', async ({ page }) => {
  await page.setViewportSize({ width: 850, height: 720 })
  const header = page.getByRole('columnheader').first()
  const handle = header.locator('.resize')
  const box = (await handle.boundingBox())!
  const width = (await header.boundingBox())!.width
  await page.evaluate(() =>
    document.addEventListener('dragstart', () => {
      ;(window as any).dragged = true
    }),
  )
  const x = box.x + box.width / 2,
    y = box.y + 10
  await page.mouse.move(x, y)
  await page.mouse.down()
  await page.mouse.move(x + 65, y, { steps: 6 })
  await expect.poll(async () => (await header.boundingBox())!.width).toBeGreaterThan(width + 45)
  await handle.dispatchEvent('pointercancel', { pointerId: 1 })
  const resized = (await header.boundingBox())!.width
  await page.mouse.move(x + 120, y)
  await page.mouse.up()
  expect((await header.boundingBox())!.width).toBe(resized)
  expect(await page.evaluate(() => !!(window as any).dragged)).toBe(false)
})

test('fase 5 · recetas mantienen el foco y muestran las columnas correctas al reordenar', async ({
  page,
}) => {
  const d = await analysisDialog(page, 'Automatización y recetas…')
  for (const kind of ['deduplicate', 'merge_columns']) {
    await d.getByLabel('Tipo de paso a añadir').selectOption(kind)
    const inputs = d.getByPlaceholder(
      kind === 'deduplicate' ? 'Columnas clave separadas por coma' : 'Columnas (separadas por coma)',
    )
    for (const text of ['Cliente, Ciudad', 'Pedido, Fecha']) {
      await d.getByRole('button', { name: 'Añadir paso' }).click()
      await inputs.last().fill('')
      await expect(inputs.last()).toBeFocused()
      await inputs.last().pressSequentially(text)
      await expect(inputs.last()).toHaveValue(text)
    }
    await d.getByRole('button', { name: 'Subir paso ' + (kind === 'deduplicate' ? 2 : 4) }).click()
    await expect(inputs.first()).toHaveValue('Pedido, Fecha')
    await expect(inputs.last()).toHaveValue('Cliente, Ciudad')
  }
})

test('fase 5 · la búsqueda conserva una ordenación completada mientras se escribe', async ({ page }) => {
  await page.evaluate(() => {
    const w = window as any,
      engine = w.engine
    w.queries = []
    w.engine = async (req: any) => {
      if (req.action !== 'query') return engine(req)
      w.queries.push(req)
      const result = await engine(req)
      if (w.queries.length === 1)
        await new Promise((resolve) => {
          w.finishSort = resolve
        })
      return result
    }
  })
  await page.getByRole('button', { name: 'Ciudad', exact: true }).click()
  await page.getByRole('button', { name: 'Orden ascendente' }).click()
  await page.waitForFunction(() => !!(window as any).finishSort)
  await page.getByLabel('Buscar en la tabla').fill('Madrid')
  await page.evaluate(() => (window as any).finishSort())
  await expect(page.locator('.query-time')).toContainText('Filtro y orden')
  const queries = await page.evaluate(() => (window as any).queries)
  expect(queries[1].sorts).toEqual(queries[0].sorts)
})

test('fase 5 · sectores distinguen Otros real del grupo de categorías restantes', async ({ page }) => {
  await openTable(page, 'Cat;Valor\nOtros;100\nA;90\nB;10\nC;5\n')
  const d = await analysisDialog(page, 'Tablas dinámicas y gráficos…')
  await d.getByRole('tab', { name: 'Gráficos' }).click()
  await d.getByLabel('Tipo de gráfico').selectOption('pie')
  await d.getByLabel('Agregación del gráfico').selectOption('avg')
  await d.getByLabel('Eje Y').selectOption('1')
  await d.getByLabel('Máx. elementos').fill('2')
  await d.getByRole('button', { name: 'Generar gráfico' }).click()
  await expect(d).toContainText('2 categorías adicionales omitidas')
  await expect(d).not.toContainText('agrupadas en')
  await d.getByLabel('Agregación del gráfico').selectOption('sum')
  await d.getByRole('button', { name: 'Generar gráfico' }).click()
  const slices = d.locator('.chartsvg path')
  await expect(slices).toHaveCount(3)
  await expect(slices.last()).toHaveCSS('cursor', 'default')
  await slices.last().dispatchEvent('click')
  await expect(d).toBeVisible()
  await expect(d).toContainText('agrupadas en «Otros (resto)»')
  await slices.first().dispatchEvent('click')
  await expect(d).toHaveCount(0)
  await expect(page.locator('.activebar')).toContainText('Otros')
  await expect(page.locator('.tr')).toHaveCount(1)
})

test('fase 5 · editar una columna fijada respeta su posición tras hacer scroll', async ({ page }) => {
  await page.setViewportSize({ width: 830, height: 720 })
  await page.getByRole('button', { name: 'Fecha', exact: true }).click()
  await page.getByRole('button', { name: 'Fijar hasta aquí' }).click()
  const grid = page.getByRole('grid')
  await grid.evaluate((el) => {
    el.scrollLeft = 210
  })
  const cell = page.locator('.tr').first().locator('.td.frozen').nth(1)
  await expect(cell).toBeVisible()
  expect(await grid.evaluate((el) => el.scrollLeft)).toBeGreaterThan(100)
  await cell.dblclick()
  const editor = page.getByLabel('Editar celda')
  await expect(editor).toBeVisible()
  expect(Math.abs((await editor.boundingBox())!.x - (await cell.boundingBox())!.x)).toBeLessThan(3)
})

test('fase 5 · teclear en una celda truncada conserva todas las pulsaciones', async ({ page }) => {
  const long = 'a'.repeat(5000)
  await openTable(page, 'id;texto\n1;' + long + '\n')
  await page.evaluate(() => {
    const w = window as any,
      engine = w.engine
    w.engine = async (req: any) => {
      if (req.action === 'cell') await new Promise((resolve) => setTimeout(resolve, 200))
      return engine(req)
    }
  })
  const cell = page.locator('.tr').first().locator('.td').nth(1)
  await cell.click()
  await page.keyboard.type('nuevo')
  await expect(page.getByLabel('Editar celda')).toHaveValue('nuevo')
  await page.keyboard.press('Enter')
  await expect(cell).toHaveText('nuevo')
  await page.getByTitle(/Deshacer/).click()
  await cell.dblclick()
  await expect(page.getByLabel('Editar celda')).toHaveValue(long)
})

test('fase 5 · ocultar el inicio de la selección permite volver a extenderla', async ({ page }) => {
  await page.locator('.tr').first().locator('.td').first().click()
  await page.keyboard.press('Shift+ArrowRight')
  await page.getByRole('button', { name: 'Pedido', exact: true }).click()
  await page.getByRole('button', { name: 'Ocultar columna' }).click()
  await page.getByRole('grid').focus()
  await page.keyboard.press('Shift+ArrowRight')
  await expect(page.locator('.selsummary')).toContainText('2 celdas')
})

test('fase 5 · validar regex distingue mayúsculas y añadir reglas invalida la exportación', async ({
  page,
}) => {
  await openTable(page, 'Estado;id\nOK;1\nok;2\n')
  const d = await analysisDialog(page, 'Auditoría y calidad…')
  await d.getByRole('tab', { name: 'Reglas de validación' }).click()
  await d.getByLabel('Regla 1', { exact: true }).selectOption('regex')
  await d.getByLabel('Patrón regla 1').fill('^OK$')
  await d.getByRole('checkbox', { name: 'Aa' }).check()
  await d.getByRole('button', { name: 'Validar datos' }).click()
  const exportBtn = d.getByRole('button', { name: 'Exportar incidencias CSV' })
  await expect(exportBtn).toBeVisible()
  await expect(d.locator('.statcard').nth(1)).toContainText('1')
  await d.getByRole('button', { name: 'Añadir regla' }).click()
  await expect(exportBtn).toHaveCount(0)
})

test('fase 5 · las columnas reservadas de SQL se insertan y ejecutan como identificadores', async ({
  page,
}) => {
  await openTable(page, 'case;null;true;false;not\nuno;dos;tres;cuatro;cinco\n')
  const d = await analysisDialog(page, 'Consola SQL…')
  const editor = d.getByLabel('Editor SQL')
  await expect(d.getByLabel('Tablas disponibles')).toContainText('separadores')
  await editor.fill('SELECT ')
  for (const name of ['case', 'null', 'true', 'false', 'not']) {
    if (name !== 'case') await page.keyboard.type(', ')
    await d.getByTitle('Insertar separadores.' + name, { exact: true }).click()
    await expect(editor).toHaveValue(new RegExp('"' + name + '"$'))
  }
  await editor.press('End')
  await page.keyboard.type(' FROM separadores')
  await d.getByRole('button', { name: 'Ejecutar', exact: true }).click()
  await expect(d.locator('.grouptable tbody tr td')).toHaveText(['uno', 'dos', 'tres', 'cuatro', 'cinco'])
})

test('fase 5 · una vista previa antigua no sustituye a la última transformación', async ({ page }) => {
  await page.getByRole('button', { name: 'Ciudad', exact: true }).click()
  await page.getByRole('button', { name: 'Transformar columna…' }).click()
  const d = page.getByRole('dialog')
  await page.evaluate(() => {
    const w = window as any,
      engine = w.engine
    w.engine = async (req: any) => {
      if (req.action === 'transform_column' && req.options.op === 'trim') {
        return new Promise((resolve) => {
          w.finishPreview = () => resolve({ data: { cells: 123, rows: 123, capped: false } })
        })
      }
      return engine(req)
    }
  })
  const preview = d.getByRole('button', { name: 'Previsualizar', exact: true })
  await preview.click()
  await page.waitForFunction(() => !!(window as any).finishPreview)
  await d.getByLabel('Transformación', { exact: true }).selectOption('upper')
  await preview.click()
  const status = d.locator('.replacepreview')
  await expect(status).toContainText('Cambiarán')
  const result = await status.textContent()
  await page.evaluate(async () => {
    ;(window as any).finishPreview()
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))
  })
  await expect(status).toHaveText(result!)
})

test('fase 5 · fórmulas envían enteros válidos para partes y grupos de captura', async ({ page }) => {
  const d = await analysisDialog(page, 'Fórmulas y columnas…')
  await page.evaluate(() => {
    const w = window as any,
      engine = w.engine
    w.ops = []
    w.engine = async (req: any) => {
      if (req.action === 'advanced_transform') w.ops.push(req.options.op)
      return engine(req)
    }
  })
  await d.getByRole('tab', { name: 'Dividir columna' }).click()
  await d.getByLabel('Máximo de partes').fill('29.5')
  await d.getByRole('button', { name: 'Vista previa', exact: true }).click()
  await expect.poll(() => page.evaluate(() => (window as any).ops[0]?.maxParts)).toBe(20)
  await d.getByRole('tab', { name: 'Extraer regex' }).click()
  await d.getByLabel('Patrón regex').fill('(PED)')
  await d.getByLabel('Grupo de captura').fill('-1.5')
  await d.getByRole('button', { name: 'Vista previa', exact: true }).click()
  await expect.poll(() => page.evaluate(() => (window as any).ops[1]?.group)).toBe(0)
})

test('fase 5 · los gráficos mantienen coordenadas finitas con valores extremos', async ({ page }) => {
  await openTable(page, 'Cat;X;Y\nA;-1e308;1e308\nB;1e308;-1e308\n')
  const d = await analysisDialog(page, 'Tablas dinámicas y gráficos…')
  await d.getByRole('tab', { name: 'Gráficos' }).click()
  await d.getByLabel('Agregación del gráfico').selectOption('sum')
  await d.getByLabel('Eje Y').selectOption('1')
  const generate = d.getByRole('button', { name: 'Generar gráfico' })
  await generate.click()
  const svg = d.locator('.chartsvg')
  await expect(svg.locator('rect')).toHaveCount(3)
  expect(await svg.innerHTML()).not.toMatch(/NaN|Infinity/)
  await d.getByLabel('Tipo de gráfico').selectOption('scatter')
  await d.getByLabel('Eje X').selectOption('1')
  await d.getByLabel('Eje Y').selectOption('2')
  await generate.click()
  await expect(svg.locator('circle')).toHaveCount(2)
  expect(await svg.innerHTML()).not.toMatch(/NaN|Infinity/)
})

test('fase 5 · la receta permite escribir 12 partes y acota valores inválidos', async ({ page }) => {
  const d = await analysisDialog(page, 'Automatización y recetas…')
  await d.getByLabel('Tipo de paso a añadir').selectOption('split_column')
  await d.getByRole('button', { name: 'Añadir paso' }).click()
  const limit = d.getByLabel('Máximo de partes paso 1')
  await limit.fill('')
  await limit.pressSequentially('12')
  await limit.blur()
  await expect(limit).toHaveValue('12')
  await limit.fill('-2.5')
  await limit.blur()
  await expect(limit).toHaveValue('2')
  await limit.fill('35')
  await limit.blur()
  await expect(limit).toHaveValue('20')
})

test('fase 5 · el menú de una cabecera parcialmente oculta permanece en pantalla', async ({ page }) => {
  await page.setViewportSize({ width: 830, height: 720 })
  const grid = page.getByRole('grid')
  const header = page.getByRole('columnheader').first()
  const button = header.getByRole('button')
  const handle = (await header.locator('.resize').boundingBox())!
  await page.mouse.move(handle.x + 3, handle.y + 10)
  await page.mouse.down()
  await page.mouse.move(handle.x + 350, handle.y + 10, { steps: 5 })
  await page.mouse.up()
  await expect.poll(async () => (await button.boundingBox())!.width).toBeGreaterThan(400)
  const left = (await button.boundingBox())!.x
  await grid.evaluate(
    (el, x) =>
      new Promise<void>((resolve) => {
        el.addEventListener('scroll', () => resolve(), { once: true })
        el.scrollLeft = x + 5
      }),
    left,
  )
  const box = (await button.boundingBox())!
  expect(box.x).toBeLessThan(0)
  await page.mouse.click(box.x + box.width - 30, box.y + 10, { button: 'right' })
  const menu = page.locator('.gridmenu')
  await expect(menu).toBeVisible()
  expect((await menu.boundingBox())!.x).toBeGreaterThanOrEqual(6)
})

test('fase 6 · el resumen solo agrega números decimales y científicos', async ({ page }) => {
  await openTable(page, 'dato;id\n0x10;1\n0B11;2\n0o10;3\n+1,5;4\n2.5e1;5\n.5;6\n')
  await page.locator('.tr').first().locator('.td').first().click()
  await page.keyboard.press('Shift+End')
  const summary = page.locator('.selsummary')
  await expect(summary).toContainText('6 celdas')
  await expect(summary).toContainText('Suma 27 · Media 9')
})

test('la cabecera marca el filtro de fecha junto al orden y se limpia al quitarlo', async ({ page }) => {
  await page.getByRole('button', { name: 'Filtros', exact: true }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Columna', { exact: true }).selectOption({ label: 'Fecha' })
  await dialog.getByLabel('Operador').selectOption('contains')
  await dialog.getByLabel('Valor', { exact: true }).fill('2026-10-16')
  await dialog.getByText('Aplicar filtros').click()
  const header = page.getByRole('columnheader', { name: /Fecha/ })
  await expect(header.locator('.filtermark')).toBeVisible()
  await expect(header.getByRole('button')).toHaveAttribute('title', 'Filtro activo en Fecha: contiene 2026-10-16')
  await expect(page.locator('.th.filtered')).toHaveCount(1)
  await page.locator('.thead').screenshot({ path: '.build/filtered-header.png' })
  await header.getByRole('button').click({ modifiers: ['Shift'] })
  await expect(header).toHaveClass(/sorted/)
  await expect(header.locator('.filtermark')).toBeVisible()
  await page.locator('.activebar').getByText('Limpiar', { exact: true }).click()
  await expect(page.locator('.filtermark')).toHaveCount(0)
  await expect(header.getByRole('button')).not.toHaveAttribute('title', /Filtro activo/)
})

test('el botón de cancelar apertura mantiene el contraste en todos los temas', async ({ page }) => {
  await page.evaluate(() => {
    const bridge = (window as any).__TAURI_INTERNALS__
    const invoke = bridge.invoke
    let cancel: () => void
    bridge.invoke = (method: string, args: any) => {
      if (args?.request?.action === 'open') {
        return new Promise((_, reject) => {
          cancel = () => reject(new Error('Apertura cancelada.'))
        })
      }
      if (args?.request?.action === 'cancel_opening') {
        cancel()
        return Promise.resolve()
      }
      return invoke(method, args)
    }
  })
  await page.getByRole('button', { name: /^Abrir archivo/ }).first().click()
  const cancel = page.getByRole('button', { name: 'Cancelar apertura' })
  await expect(cancel).toBeVisible()
  for (const theme of themes.map((t) => t.id).filter((id) => id !== 'system')) {
    await page.evaluate((id) => (document.documentElement.dataset.theme = id), theme)
    const toast = page.locator('.toast')
    const ink = await toast.evaluate((el) => getComputedStyle(el).backgroundColor)
    const bg = await toast.evaluate((el) => getComputedStyle(el).color)
    expect(ink).not.toBe(bg)
    await expect(cancel).toHaveCSS('color', ink)
    await expect(cancel).toHaveCSS('background-color', bg)
  }
  await cancel.focus()
  await cancel.press('Enter')
  await expect(cancel).toBeHidden()
})

test('la consola SQL propone corregir FROM con una columna JSON sin ejecutar el cambio', async ({ page }) => {
  await openTable(
    page,
    JSON.stringify([{ cliente: { comunidad: 'Madrid' } }, { cliente: { comunidad: 'Galicia' } }]),
  )
  const d = await analysisDialog(page, 'Consola SQL…')
  const editor = d.getByLabel('Editor SQL')
  await editor.fill('SELECT * FROM "cliente.comunidad" == "Madrid"')
  await expect(d.locator('.sqlpreview')).toHaveText(
    `SELECT * FROM "separadores" WHERE "cliente.comunidad" = 'Madrid'`,
  )
  await d.getByRole('button', { name: 'Ejecutar', exact: true }).click()
  await expect(d.getByRole('alert')).toContainText('Falta la tabla')
  await d.getByRole('button', { name: 'Aplicar sugerencia' }).click()
  await expect(d.locator('.grouptable')).toHaveCount(0)
  await d.getByRole('button', { name: 'Ejecutar', exact: true }).click()
  await expect(d.locator('.grouptable tbody td')).toHaveText(['Madrid'])
  await editor.fill(`SELECT * FROM "separadores" WHERE "cliente.comunidad" = 'A == B'`)
  await expect(d.getByRole('button', { name: 'Aplicar sugerencia' })).toHaveCount(0)
  await expect(d.locator('.grouptable')).toHaveCount(0)
})

test('la ayuda SQL crea filtros literales y recuentos con las tablas abiertas', async ({ page }) => {
  await openTable(page, "id;cliente.nombre\n1;O'Neil_10%\n2;O'NeilA10x\n3;O'Neil_10%\n")
  const d = await analysisDialog(page, 'Consola SQL…')
  const help = d.getByRole('button', { name: 'Ayuda SQL' })
  await help.click()
  const guide = d.getByRole('region', { name: 'Crear una consulta' })
  await guide.getByLabel('Tabla', { exact: true }).selectOption('1')
  await expect(guide.getByLabel('Columna')).toContainText('Ciudad')
  await guide.getByLabel('Tabla', { exact: true }).selectOption('0')
  await guide.getByLabel('Columna').selectOption({ label: 'cliente.nombre' })
  await guide.getByLabel('Operación').selectOption('contains')
  await guide.getByLabel('Valor', { exact: true }).fill("O'Neil_10%")
  await expect(guide.getByLabel('Valor', { exact: true })).toBeFocused()
  await expect(d.getByLabel('Editor SQL')).toHaveValue('SELECT * FROM "separadores" LIMIT 50')
  await guide.getByRole('button', { name: 'Usar consulta' }).click()
  await d.getByRole('button', { name: 'Ejecutar', exact: true }).click()
  await expect(d.locator('.grouptable tbody tr')).toHaveCount(2)
  await help.click()
  await guide.getByLabel('Columna').selectOption({ label: 'cliente.nombre' })
  await guide.getByLabel('Operación').selectOption('count')
  await guide.getByRole('button', { name: 'Usar consulta' }).click()
  await d.getByRole('button', { name: 'Ejecutar', exact: true }).click()
  await expect(d.locator('.grouptable tbody tr').first().locator('td')).toHaveText(["O'Neil_10%", '2'])
})

test('la ayuda SQL permite filtrar un archivo grande que supera el límite del motor', async ({ page }) => {
  await expect(page.locator('.resultcount')).toHaveText('1.000.000 filas')
  const d = await analysisDialog(page, 'Consola SQL…')
  await expect(d.getByLabel('Tablas disponibles')).toContainText('Límite SQL de 500.000 filas')
  await d.getByLabel('Editor SQL').fill('SELECT * FROM "Ciudad" == "Sevilla"')
  await d.getByRole('button', { name: 'Filtrar en la tabla' }).click()
  await expect(d).toBeHidden()
  await expect(page.locator('.resultcount')).toHaveText('500.000 de 1.000.000 filas')
})

test('comparar reserva id e ID antes de emparejar cabeceras por minúsculas', async ({ page }) => {
  await openTable(page, 'id;ID;Ciudad\n1;A;Madrid\n2;B;Vigo\n')
  await page.evaluate((path) => {
    const host = (window as any).__TAURI_INTERNALS__
    const invoke = host.invoke
    host.invoke = (method: string, args: any) =>
      method === 'pick' ? Promise.resolve([path]) : invoke(method, args)
  }, process.cwd() + '/docs/pruebas-2.0.14/casos/adv_col_b.csv')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Comparar con otro archivo…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('button', { name: 'Abrir otro archivo…' }).click()
  await expect(dialog.getByLabel('Comparar con').locator('option:checked')).toHaveText('adv_col_b.csv')
  await expect(dialog.getByLabel('Emparejar por', { exact: true })).toHaveValue('0')
  for (const sensitive of [true, false]) {
    await dialog.getByLabel('Distinguir mayúsculas en los valores').setChecked(sensitive)
    await dialog.getByRole('button', { name: 'Comparar', exact: true }).click()
    await expect(dialog.locator('.statcard b')).toHaveText(['0', '0', '0', '2'])
    await dialog.getByRole('button', { name: 'Cambiar configuración' }).click()
  }
})

test('comparar identifica las columnas repetidas por posición', async ({ page }) => {
  const copied = await mockClipboard(page)
  await openTable(page, 'Valor;Valor;Pedido\n10;20;P1\n30;40;P2\n')
  await page.evaluate((path) => {
    const host = (window as any).__TAURI_INTERNALS__
    const invoke = host.invoke
    host.invoke = (method: string, args: any) =>
      method === 'pick' ? Promise.resolve([path]) : invoke(method, args)
  }, process.cwd() + '/docs/pruebas-2.0.15/casos/adv_rep_b.csv')
  const d = await analysisDialog(page, 'Comparar con otro archivo…')
  await d.getByRole('button', { name: 'Abrir otro archivo…' }).click()
  await expect(d.getByLabel('Emparejar por', { exact: true })).toHaveValue('2')
  await expect(d.locator('.diffchoices label')).toHaveText(['Valor (columna 1)', 'Valor (columna 2)'])
  await d.getByLabel('Comparar Valor (columna 2)').uncheck()
  await d.getByRole('button', { name: 'Comparar', exact: true }).click()
  await expect(d.locator('.statcard b')).toHaveText(['0', '0', '0', '2'])
  await d.getByText('Cambiar configuración').click()
  await d.getByLabel('Comparar Valor (columna 2)').check()
  await d.getByLabel('Comparar Valor (columna 1)').uncheck()
  await d.getByRole('button', { name: 'Comparar', exact: true }).click()
  await expect(d.locator('.statcard b')).toHaveText(['0', '0', '1', '1'])
  await expect(d.locator('tbody')).toContainText('Valor (columna 2)')
  await d.getByRole('button', { name: 'Copiar TSV', exact: true }).click()
  await expect.poll(async () => (await copied())[0]).toContain('Valor (columna 2)\t40\t99')
})

test('comparar sale de la espera si falla la lectura de B y permite sustituirlo', async ({ page }) => {
  await page.evaluate((paths) => {
    const w = window as any
    const engine = w.engine
    const host = w.__TAURI_INTERNALS__
    const invoke = host.invoke
    host.invoke = (method: string, args: any) =>
      method === 'pick' ? Promise.resolve([paths.shift()]) : invoke(method, args)
    w.detections = 0
    w.engine = async (req: any) => {
      if (req.action === 'detect_diff_key') w.detections++
      const result = await engine(req)
      if (req.action === 'open' && req.path.endsWith('/A.csv')) {
        result.data.info.status.ready = false
        result.data.info.status.error = 'Error de lectura simulado'
      }
      return result
    }
  }, ['A.csv', 'B-orden.csv'].map((name) => process.cwd() + '/docs/pruebas-2.0.15/casos/' + name))
  const d = await analysisDialog(page, 'Comparar con otro archivo…')
  await d.getByRole('button', { name: 'Abrir segundo archivo…' }).click()
  await expect(d.getByRole('alert')).toContainText('Error de lectura simulado')
  await expect(d.getByText(/Esperando a que|Buscando una clave/)).toHaveCount(0)
  await expect(d.getByRole('button', { name: 'Comparar', exact: true })).toBeDisabled()
  expect(await page.evaluate(() => (window as any).detections)).toBe(0)
  await d.getByRole('button', { name: 'Abrir otro archivo…' }).click()
  await expect(d.getByRole('alert')).toHaveCount(0)
  await expect(d.getByRole('button', { name: 'Comparar', exact: true })).toBeEnabled()
  expect(await page.evaluate(() => (window as any).detections)).toBe(1)
})

test('agrupar muestra importes muy pequeños con su signo y conserva los ceros', async ({ page }) => {
  await openTable(page, 'Ciudad;Importe\nVigo;-0,10\nVigo;0,100001\nSur;-0,000001\nNorte;0\n')
  const d = await analysisDialog(page, 'Agrupar por…')
  await d.getByLabel('Agrupar por', { exact: true }).selectOption({ label: 'Ciudad' })
  await d.getByLabel('Calcular sobre', { exact: true }).selectOption({ label: 'Importe' })
  await d.getByRole('button', { name: 'Calcular', exact: true }).click()
  const cells = (city: string) => d.locator('.grouptable tbody tr', { hasText: city }).locator('td')
  await expect(cells('Vigo').nth(2)).toHaveText('0,000001')
  await expect(cells('Vigo').nth(3)).toHaveText('0,0000005')
  await expect(cells('Sur').nth(2)).toHaveText('-0,000001')
  await expect(cells('Norte').nth(2)).toHaveText('0')
})

test('NEW-10 y NEW-11: excluidas con posición y duplicados solo en B', async ({ page }) => {
  const copied = await mockClipboard(page)
  await openTable(page, 'Valor;Valor;Pedido\n10;20;P1\n30;40;P2\n')
  await page.evaluate((path) => {
    const host = (window as any).__TAURI_INTERNALS__
    const invoke = host.invoke
    host.invoke = (method: string, args: any) =>
      method === 'pick' ? Promise.resolve([path]) : invoke(method, args)
  }, process.cwd() + '/docs/pruebas-2.0.15/casos/adv_rep_b.csv')
  const d = await analysisDialog(page, 'Comparar con otro archivo…')
  await d.getByRole('button', { name: 'Abrir otro archivo…' }).click()
  await d.getByLabel('Comparar Valor (columna 1)').uncheck()
  await d.getByRole('button', { name: 'Comparar', exact: true }).click()
  await expect(d).toContainText('Excluidas: Valor (columna 1).')
  await d.getByRole('button', { name: 'Copiar TSV', exact: true }).click()
  await expect.poll(async () => (await copied())[0]).toContain('Valor (columna 2)\t40\t99')
})

test('NEW-12: precisión decimal unificada en agrupar y estadísticas sin saltos en 0,0001', async ({ page }) => {
  await openTable(
    page,
    [
      'Grupo;Importe',
      'Cero;0',
      'CeroNeg;-0,0',
      'Decima;0,1',
      'Micro;0,000001',
      'MedioMicro;0,0000005',
      'NegMicro;-0,000001',
      'Frontera;0,00015',
      'DiezMil;0,100001',
      'UnoFrac;1,000001',
      'Grande;2892131764,17',
    ].join('\n') + '\n',
  )
  const d = await analysisDialog(page, 'Agrupar por…')
  await d.getByLabel('Agrupar por', { exact: true }).selectOption({ label: 'Grupo' })
  await d.getByLabel('Calcular sobre', { exact: true }).selectOption({ label: 'Importe' })
  await d.getByRole('button', { name: 'Calcular', exact: true }).click()
  const val = (group: string) =>
    d
      .locator('.grouptable tbody tr')
      .filter({ has: page.getByRole('cell', { name: group, exact: true }) })
      .locator('td')
      .nth(2)
  await expect(val('Cero')).toHaveText('0')
  await expect(val('CeroNeg')).toHaveText('0')
  await expect(val('Decima')).toHaveText('0,1')
  await expect(val('Micro')).toHaveText('0,000001')
  await expect(val('MedioMicro')).toHaveText('0,0000005')
  await expect(val('NegMicro')).toHaveText('-0,000001')
  await expect(val('Frontera')).toHaveText('0,00015')
  await expect(val('DiezMil')).toHaveText('0,100001')
  await expect(val('UnoFrac')).toHaveText('1,000001')
  await expect(val('Grande')).toHaveText('2.892.131.764,17')
  await expect(val('Frontera')).toHaveAttribute('title', '0.00015')
  await d.getByRole('button', { name: 'Listo' }).click()
})

test('NEW-12: estadísticas y barra de selección preservan importes pequeños', async ({ page }) => {
  await openTable(page, 'Grupo;Importe\nA;0,000001\nB;0,000001\n')
  await page.getByRole('button', { name: 'Importe', exact: true }).click()
  await page.getByRole('button', { name: 'Estadísticas de columna' }).click()
  const stats = page.getByRole('dialog')
  await expect(stats.locator('.statcard', { hasText: 'Suma' }).locator('b')).toHaveText('0,000002')
  await expect(stats.locator('.statcard', { hasText: 'Media' }).locator('b')).toHaveText('0,000001')
  await expect(stats.locator('.statcard', { hasText: 'Media' }).locator('b')).toHaveAttribute('title', '0.000001')
  await stats.getByRole('button', { name: 'Listo' }).click()
  // Check selection summary bar (2+ selected cells)
  const cells = page.locator('[role="gridcell"]')
  await cells.nth(1).click()
  await cells.nth(3).click({ modifiers: ['Shift'] })
  await expect(page.locator('.selsummary')).toContainText('Suma 0,000002 · Media 0,000001')
  await expect(page.locator('.selsummary')).toHaveAttribute('title', /Suma: 0\.000002/)
})

test('NEW-11 (caso 51): duplicados solo en B con etiquetas separadas y flecha en TSV', async ({ page }) => {
  const copied = await mockClipboard(page)
  await openTable(page, 'Pedido;Valor\nP1;20\nP2;40\n')
  await page.evaluate((path) => {
    const host = (window as any).__TAURI_INTERNALS__
    const invoke = host.invoke
    host.invoke = (method: string, args: any) =>
      method === 'pick' ? Promise.resolve([path]) : invoke(method, args)
  }, process.cwd() + '/docs/pruebas-2.0.17/casos/b_dup_b.csv')
  const d = await analysisDialog(page, 'Comparar con otro archivo…')
  await d.getByRole('button', { name: 'Abrir otro archivo…' }).click()
  await expect(d.getByLabel('Emparejar por', { exact: true })).toHaveValue('0')
  await d.locator('summary').click()
  await d.getByLabel('Emparejar Valor', { exact: true }).selectOption('2')
  await d.getByRole('button', { name: 'Comparar', exact: true }).click()
  await expect(d.locator('.statcard b')).toHaveText(['0', '0', '1', '1'])
  await expect(d).toContainText('Valor (columna 2)')
  await expect(d.locator('tbody')).toContainText('Valor')
  await expect(d.locator('tbody')).toContainText('Valor (columna 3)')
  await d.getByRole('button', { name: 'Copiar TSV', exact: true }).click()
  await expect.poll(async () => (await copied())[0]).toContain('Valor → Valor (columna 3)\t40\t99')
})

test('colisión de etiquetas con flecha en emparejamiento automático (rápido, disco, portapapeles, CSV y TSV)', async ({
  page,
}) => {
  const dir = await mkdtemp(join(tmpdir(), 'folio-arrow-auto-'))
  try {
    const fileB = join(dir, 'auto1.csv')
    await writeFile(fileB, 'ID;Valor;Valor;Valor → Valor (columna 2)\nP1;11;0;21\n', 'utf8')
    const copied = await mockClipboard(page)
    await openTable(page, 'ID;Valor;Valor → Valor (columna 2)\nP1;10;20\n')
    await page.evaluate((path) => {
      const host = (window as any).__TAURI_INTERNALS__
      const invoke = host.invoke
      ;(window as any).__exports = []
      host.invoke = async (method: string, args: any) => {
        if (method === 'pick') return [path]
        if (method === 'export_diff') {
          const res = await (window as any).engine({
            action: 'diff_page',
            report: args.report,
            filter: args.filter,
            start: 0,
          })
          ;(window as any).__exports.push({
            csv: args.csv,
            filter: args.filter,
            rows: Array.isArray(res) ? res : res.data,
          })
          return args.csv ? 'Diferencias.csv' : 'Diferencias.tsv'
        }
        return invoke(method, args)
      }
    }, fileB)

    const expected = [
      ['Valor (columna 2) → Valor (columna 2)', '10', '11'],
      ['Valor → Valor (columna 2)', '20', '21'],
    ]
    const d = await analysisDialog(page, 'Comparar con otro archivo…')
    await d.getByRole('button', { name: 'Abrir otro archivo…' }).click()
    await expect(d.getByLabel('Emparejar por', { exact: true })).toHaveValue('0')

    // Quick mode
    await d.getByLabel('Modo de comparación').selectOption('quick')
    await d.getByRole('button', { name: 'Comparar', exact: true }).click()
    await expect(d.locator('.statcard b')).toHaveText(['0', '0', '1', '0'])
    await d.getByRole('button', { name: 'Copiar TSV', exact: true }).click()
    await expect.poll(async () => (await copied()).length).toBe(1)
    const quickLines = (await copied())[0].split('\n').map((l) => l.split('\t'))
    expect(quickLines[0]).toEqual(['Tipo', 'Clave', 'Columna', 'Antes', 'Después'])
    expect(quickLines.slice(1).map((r) => r.slice(2))).toEqual(expected)
    await d.getByRole('button', { name: 'Exportar todo a CSV', exact: true }).click()
    await expect.poll(() => page.evaluate(() => (window as any).__exports.length)).toBe(1)

    // Disk mode
    await d.getByRole('button', { name: 'Cambiar configuración' }).click()
    await d.getByLabel('Modo de comparación').selectOption('disk')
    await d.getByRole('button', { name: 'Comparar', exact: true }).click()
    await expect(d.locator('.statcard b')).toHaveText(['0', '0', '1', '0'])
    await d.getByRole('button', { name: 'Copiar página TSV', exact: true }).click()
    await expect.poll(async () => (await copied()).length).toBe(2)
    const diskLines = (await copied())[1].split('\n').map((l) => l.split('\t'))
    expect(diskLines[0]).toEqual(['Tipo', 'Clave', 'Columna', 'Antes', 'Después'])
    expect(diskLines.slice(1).map((r) => r.slice(2))).toEqual(expected)
    await d.getByRole('button', { name: 'Exportar todo a CSV', exact: true }).click()
    await expect.poll(() => page.evaluate(() => (window as any).__exports.length)).toBe(2)
    await d.getByRole('button', { name: 'Exportar todo a TSV', exact: true }).click()
    await expect.poll(() => page.evaluate(() => (window as any).__exports.length)).toBe(3)

    const exports = await page.evaluate(() => (window as any).__exports)
    expect(exports.map((e: any) => e.csv)).toEqual([true, true, false])
    for (const exp of exports) {
      const cols = exp.rows[0].changes.map((c: any) => [c.column, c.before, c.after])
      expect(cols).toEqual(expected)
      expect(new Set(cols.map((c: any) => c[0])).size).toBe(2)
    }
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
})

test('autodetección correcta de separador en notas multilínea (apertura, comparación, portapapeles y CSV)', async ({
  page,
}) => {
  const dir = await mkdtemp(join(tmpdir(), 'folio-notas-detect-'))
  try {
    const note = 'Entrega pendiente\nCliente avisado\nRevisar mañana'
    let n0 = 'ID;Notas;Precio\n'
    let n1 = 'ID;Notas;Precio\n'
    for (let j = 1; j <= 10; j++) {
      n0 += `${j};"${note}";${j === 1 ? 25 : 10}\n`
      n1 += `${j};"${note}";${j === 1 ? 26 : 10}\n`
    }
    const notas1 = join(dir, 'notas1.csv')
    await writeFile(notas1, n1, 'utf8')

    const copied = await mockClipboard(page)
    await openTable(page, n0)
    await expect(page.locator('.resultcount')).toHaveText('10 filas')
    await expect(page.locator('.separator-info')).toContainText('Punto y coma')
    await expect(page.getByRole('button', { name: 'ID', exact: true })).toBeVisible()
    await expect(page.getByRole('button', { name: 'Notas', exact: true })).toBeVisible()
    await expect(page.getByRole('button', { name: 'Precio', exact: true })).toBeVisible()

    await page.evaluate((path) => {
      const host = (window as any).__TAURI_INTERNALS__
      const invoke = host.invoke
      ;(window as any).__exports = []
      host.invoke = async (method: string, args: any) => {
        if (method === 'pick') return [path]
        if (method === 'export_diff') {
          const res = await (window as any).engine({
            action: 'diff_page',
            report: args.report,
            filter: args.filter,
            start: 0,
          })
          ;(window as any).__exports.push({
            csv: args.csv,
            rows: Array.isArray(res) ? res : res.data,
          })
          return args.csv ? 'Informe.csv' : 'Informe.tsv'
        }
        return invoke(method, args)
      }
    }, notas1)

    const d = await analysisDialog(page, 'Comparar con otro archivo…')
    await d.getByRole('button', { name: 'Abrir otro archivo…' }).click()
    await expect(d.getByLabel('Emparejar por', { exact: true })).toHaveValue('0')
    await d.getByRole('button', { name: 'Comparar', exact: true }).click()
    await expect(d.locator('.statcard b')).toHaveText(['0', '0', '1', '9'])
    await d.getByRole('button', { name: 'Copiar TSV', exact: true }).click()
    await expect.poll(async () => (await copied())[0]).toContain('Precio\t25\t26')
    await d.getByRole('button', { name: 'Exportar todo a CSV', exact: true }).click()
    await expect.poll(() => page.evaluate(() => (window as any).__exports.length)).toBe(1)
    const exp = await page.evaluate(() => (window as any).__exports[0])
    expect(exp.csv).toBe(true)
    expect(exp.rows[0].changes[0].column).toBe('Precio')
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
})

test('autodetección correcta de separador en cabeceras multilínea con flechas (disco y TSV)', async ({
  page,
}) => {
  const dir = await mkdtemp(join(tmpdir(), 'folio-multi-detect-'))
  try {
    const m0 = 'ID;"A\nB";"A\nB → A\nB (columna 2)";"A\nB (columna 2) → A\nB (columna 2)"\nP1;0;1;2\n'
    const m1 = 'ID;"A\nB";"A\nB";"A\nB → A\nB (columna 2)";"A\nB (columna 2) → A\nB (columna 2)"\nP1;100;999;101;102\n'
    const multi1 = join(dir, 'multi1.csv')
    await writeFile(multi1, m1, 'utf8')

    await openTable(page, m0)
    await expect(page.locator('.resultcount')).toHaveText('1 filas')
    await expect(page.locator('.separator-info')).toContainText('Punto y coma')

    await page.evaluate((path) => {
      const host = (window as any).__TAURI_INTERNALS__
      const invoke = host.invoke
      ;(window as any).__exports = []
      host.invoke = async (method: string, args: any) => {
        if (method === 'pick') return [path]
        if (method === 'export_diff') {
          const res = await (window as any).engine({
            action: 'diff_page',
            report: args.report,
            filter: args.filter,
            start: 0,
          })
          ;(window as any).__exports.push({
            csv: args.csv,
            rows: Array.isArray(res) ? res : res.data,
          })
          return args.csv ? 'Informe.csv' : 'Informe.tsv'
        }
        return invoke(method, args)
      }
    }, multi1)

    const dm = await analysisDialog(page, 'Comparar con otro archivo…')
    await dm.getByRole('button', { name: 'Abrir otro archivo…' }).click()
    await expect(dm.getByLabel('Emparejar por', { exact: true })).toHaveValue('0')
    await dm.getByLabel('Modo de comparación').selectOption('disk')
    await dm.getByRole('button', { name: 'Comparar', exact: true }).click()
    await expect(dm.locator('.statcard b')).toHaveText(['0', '0', '1', '0'])
    await dm.getByRole('button', { name: 'Exportar todo a TSV', exact: true }).click()
    await expect.poll(() => page.evaluate(() => (window as any).__exports.length)).toBe(1)
    const multiExport = await page.evaluate(() => (window as any).__exports[0])
    expect(multiExport.csv).toBe(false)
    const cols = multiExport.rows[0].changes.map((c: any) => c.column)
    expect(cols).toHaveLength(3)
    expect(new Set(cols).size).toBe(3)
    expect(cols[0]).toContain('\n')
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
})

test('colisión de etiquetas con flecha en emparejamiento manual (rápido, disco, portapapeles, CSV y TSV)', async ({
  page,
}) => {
  const dir = await mkdtemp(join(tmpdir(), 'folio-arrow-manual-'))
  try {
    const fileB = join(dir, 'flecha1.csv')
    await writeFile(fileB, 'ID;Valor;Valor;Otro\nP1;0;11;21\n', 'utf8')
    const copied = await mockClipboard(page)
    await openTable(page, 'ID;Valor;Valor → Valor (columna 3)\nP1;10;20\n')
    await page.evaluate((path) => {
      const host = (window as any).__TAURI_INTERNALS__
      const invoke = host.invoke
      ;(window as any).__exports = []
      host.invoke = async (method: string, args: any) => {
        if (method === 'pick') return [path]
        if (method === 'export_diff') {
          const res = await (window as any).engine({
            action: 'diff_page',
            report: args.report,
            filter: args.filter,
            start: 0,
          })
          ;(window as any).__exports.push({
            csv: args.csv,
            filter: args.filter,
            rows: Array.isArray(res) ? res : res.data,
          })
          return args.csv ? 'Diferencias.csv' : 'Diferencias.tsv'
        }
        return invoke(method, args)
      }
    }, fileB)

    const expected = [
      ['Valor (columna 2) → Valor (columna 3)', '10', '11'],
      ['Valor → Valor (columna 3)', '20', '21'],
    ]
    const d = await analysisDialog(page, 'Comparar con otro archivo…')
    await d.getByRole('button', { name: 'Abrir otro archivo…' }).click()
    await expect(d.getByLabel('Emparejar por', { exact: true })).toHaveValue('0')
    await d.locator('summary').click()
    await d.getByLabel('Emparejar Valor', { exact: true }).selectOption('2')
    await d.getByLabel('Emparejar Valor → Valor (columna 3)', { exact: true }).selectOption('3')

    // Quick mode
    await d.getByLabel('Modo de comparación').selectOption('quick')
    await d.getByRole('button', { name: 'Comparar', exact: true }).click()
    await expect(d.locator('.statcard b')).toHaveText(['0', '0', '1', '0'])
    await d.getByRole('button', { name: 'Copiar TSV', exact: true }).click()
    await expect.poll(async () => (await copied()).length).toBe(1)
    const quickLines = (await copied())[0].split('\n').map((l) => l.split('\t'))
    expect(quickLines[0]).toEqual(['Tipo', 'Clave', 'Columna', 'Antes', 'Después'])
    expect(quickLines.slice(1).map((r) => r.slice(2))).toEqual(expected)
    await d.getByRole('button', { name: 'Exportar todo a CSV', exact: true }).click()
    await expect.poll(() => page.evaluate(() => (window as any).__exports.length)).toBe(1)

    // Disk mode
    await d.getByRole('button', { name: 'Cambiar configuración' }).click()
    await d.getByLabel('Modo de comparación').selectOption('disk')
    await d.getByRole('button', { name: 'Comparar', exact: true }).click()
    await expect(d.locator('.statcard b')).toHaveText(['0', '0', '1', '0'])
    await d.getByRole('button', { name: 'Copiar página TSV', exact: true }).click()
    await expect.poll(async () => (await copied()).length).toBe(2)
    const diskLines = (await copied())[1].split('\n').map((l) => l.split('\t'))
    expect(diskLines[0]).toEqual(['Tipo', 'Clave', 'Columna', 'Antes', 'Después'])
    expect(diskLines.slice(1).map((r) => r.slice(2))).toEqual(expected)
    await d.getByRole('button', { name: 'Exportar todo a CSV', exact: true }).click()
    await expect.poll(() => page.evaluate(() => (window as any).__exports.length)).toBe(2)
    await d.getByRole('button', { name: 'Exportar todo a TSV', exact: true }).click()
    await expect.poll(() => page.evaluate(() => (window as any).__exports.length)).toBe(3)

    const exports = await page.evaluate(() => (window as any).__exports)
    expect(exports.map((e: any) => e.csv)).toEqual([true, true, false])
    for (const exp of exports) {
      const cols = exp.rows[0].changes.map((c: any) => [c.column, c.before, c.after])
      expect(cols).toEqual(expected)
      expect(new Set(cols.map((c: any) => c[0])).size).toBe(2)
    }
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
})

test('vista previa permite sobrescribir manualmente el separador autodetectado', async ({ page }) => {
  writeFileSync(delimited, 'a,b;c\n1,2;3\n4,5;6\n')
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog.locator('.previewsummary')).toContainText('Coma')
  await expect(dialog.locator('.widthtag')).toHaveText('2 columnas')
  await expect(dialog.getByText(/Confianza baja/)).toContainText('También encaja Punto y coma')
  const sep = dialog.getByLabel('Separador', { exact: true })
  await sep.selectOption(';')
  await expect(dialog.locator('.widthtag')).toHaveText('2 columnas')
  await expect(dialog.getByRole('columnheader', { name: 'a,b' })).toBeVisible()
  await expect(dialog.getByText(/Confianza baja/)).toHaveCount(0)
  await dialog.getByRole('button', { name: 'Abrir archivo', exact: true }).click()
  await expect(page.locator('.resultcount')).toHaveText('2 filas')
  await expect(page.locator('.separator-info')).toContainText('Punto y coma')
  await expect(page.getByText('1,2', { exact: true })).toBeVisible()
})

// A browser reload alone leaves the test bridge running. Release its copy so
// recovery must open the on-disk file and execute the saved query again.
async function releaseDocument(page: import('@playwright/test').Page) {
  await page.evaluate(() => (window as any).engine({ action: 'interrupt_test_session' }))
}

test('recupera el formato y la búsqueda tras interrumpir una sesión y permite descartarla', async ({
  page,
}) => {
  writeFileSync(delimited, 'ID;Ciudad\n1;Madrid\n2;Vigo\n')
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Separador', { exact: true }).selectOption(';')
  await dialog.getByRole('button', { name: 'Abrir archivo', exact: true }).click()
  await expect(page.locator('.resultcount')).toHaveText('2 filas')
  await page.getByLabel('Buscar en la tabla').fill('Madrid')
  await expect(page.locator('.resultcount')).toContainText('de 2')
  await releaseDocument(page)
  await page.reload()
  await expect(dialog).toContainText('Separadores.dat')
  await dialog.getByRole('button', { name: 'Recuperar sesión' }).click()
  await expect(page.getByLabel('Buscar en la tabla')).toHaveValue('Madrid')
  await expect(page.locator('.resultcount')).toContainText('de 2')
  await expect(page.locator('.separator-info')).toContainText('Punto y coma')
  await releaseDocument(page)
  await page.reload()
  await dialog.getByRole('button', { name: 'Descartar sesión' }).click()
  await expect(dialog).toHaveCount(0)
  await page.reload()
  await expect(dialog).toHaveCount(0)
  await expect(page.getByText('PED-34850', { exact: true })).toBeVisible()
})

test('descarta filtros si cambian las cabeceras y borra la sesión al desactivarla', async ({ page }) => {
  writeFileSync(delimited, 'ID;Ciudad\n1;Madrid\n2;Vigo\n')
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('button', { name: 'Abrir archivo', exact: true }).click()
  await expect(page.locator('.resultcount')).toHaveText('2 filas')
  await page.getByLabel('Buscar en la tabla').fill('Madrid')
  await expect(page.locator('.resultcount')).toContainText('de 2')
  await releaseDocument(page)
  writeFileSync(delimited, 'ID;País\n1;Italia\n2;Francia\n')
  await page.reload()
  await dialog.getByRole('button', { name: 'Recuperar sesión' }).click()
  await expect(page.locator('.resultcount')).toHaveText('2 filas')
  await expect(page.getByLabel('Buscar en la tabla')).toHaveValue('')
  await page.getByText('Preferencias', { exact: true }).click()
  await dialog.getByRole('checkbox', { name: /Recordar rutas/ }).uncheck()
  await dialog.getByText('Listo', { exact: true }).click()
  await expect.poll(() => page.evaluate(() => localStorage.getItem('folio:session-v1'))).toBe('[]')
  await page.reload()
  await expect(page.getByText('PED-34850', { exact: true })).toBeVisible()
})

test('recupera ediciones desde disco tras perder la memoria del motor y bloquea un original cambiado', async ({ page }) => {
  writeFileSync(delimited, 'ID;Ciudad\n1;Madrid\n2;Vigo\n')
  await page.getByRole('button', { name: 'Abrir con vista previa' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('button', { name: 'Abrir archivo', exact: true }).click()
  await expect(page.locator('.resultcount')).toHaveText('2 filas')
  await page.getByText('Madrid', { exact: true }).dblclick()
  const input = page.getByLabel('Editar celda')
  await input.fill('Sevilla')
  await input.press('Enter')
  await expect(page.getByText('Sevilla', { exact: true })).toBeVisible()
  await releaseDocument(page)
  await page.reload()
  await dialog.getByRole('button', { name: 'Recuperar sesión' }).click()
  await expect(page.getByText('Sevilla', { exact: true })).toBeVisible()
  await expect(page.locator('.dot').first()).toBeVisible()
  writeFileSync(delimited, 'ID;Ciudad\n1;Granada\n2;Vigo\n')
  await page.getByRole('button', { name: 'Guardar como', exact: true }).click()
  await dialog.getByRole('button', { name: 'Elegir destino…' }).click()
  await expect(page.getByText(/El archivo ha cambiado en disco/).first()).toBeVisible()
  await releaseDocument(page)
  await page.reload()
  await dialog.getByRole('button', { name: 'Recuperar sesión' }).click()
  await expect(page.getByText(/Copia conservada en/)).toBeVisible()
  await expect(page.getByText('Granada', { exact: true })).toBeVisible()
})

test('la auditoría distingue líneas físicas y campos de más o de menos', async ({ page }) => {
  await openTable(page, 'ID;Nota\n1;"uno\ndos"\n2;normal\n3\n4;extra;otro\n5;normal\n')
  const dialog = await analysisDialog(page, 'Auditoría y calidad…')
  await dialog.getByRole('button', { name: 'Analizar calidad' }).click()
  const details = dialog.locator('.structureissues')
  await expect(details.locator('summary')).toContainText('2 registros afectados')
  await details.locator('summary').click()
  await expect(details.getByRole('listitem').first()).toHaveText('Línea 5 · 1 campo')
  await expect(details.getByRole('listitem').last()).toHaveText('Línea 6 · 3 campos')
  await dialog.getByRole('button', { name: 'Exportar incidencias de estructura (CSV)' }).click()
  await expect(dialog).toContainText('Registros afectados exportados')
  expect(await page.evaluate(() => (window as any).__auditSave)).toMatchObject({
    format: 'structure-csv', options: { filtered: false },
  })
})

test('un token de recuperación dañado permite descartar la sesión', async ({ page }) => {
  await openTable(page, 'ID;Ciudad\n1;Madrid\n2;Vigo\n')
  await releaseDocument(page)
  await page.evaluate(() => {
    const key = 'folio:session-v1'
    const tabs = JSON.parse(localStorage.getItem(key)!)
    tabs[0].recoveryToken = 'invalid/token'
    localStorage.setItem(key, JSON.stringify(tabs))
  })
  await page.reload()
  await page.getByRole('button', { name: 'Descartar sesión' }).click()
  await expect(page.getByRole('dialog')).toHaveCount(0)
  await expect.poll(() => page.evaluate(() => localStorage.getItem('folio:session-v1'))).toBe('[]')
})

test('menú de análisis y foco del teclado en ventanas pequeñas', async ({ page }) => {
  await openTable(page, 'ID;Ciudad\n1;Madrid\n2;Vigo\n')
  await page.setViewportSize({ width: 800, height: 530 })
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  const menu = page.locator('.popup.analyzemenu')
  await expect(menu).toBeVisible()
  expect(await menu.evaluate((el) => el.getBoundingClientRect().bottom)).toBeLessThanOrEqual(530)
  const last = menu.getByRole('button').last()
  await last.scrollIntoViewIfNeeded()
  await expect(last).toBeInViewport()
  await page.keyboard.press('Escape')
  await page.setViewportSize({ width: 695, height: 435 })
  await expect
    .poll(() => page.locator('.toolbar').evaluate((el) => el.scrollWidth <= el.clientWidth))
    .toBe(true)
  await page.getByText('Madrid', { exact: true }).click()
  const grid = page.locator('.grid')
  await expect(grid).toBeFocused()
  await page.keyboard.press('Tab')
  await expect(grid).not.toBeFocused()
})

test('copiar como JSON conserva las comas decimales y separadores finales', async ({ page }) => {
  const copied = await mockClipboard(page)
  await openTable(page, 'a;b;c;d;e\n500,00;1,5;5.;5,;3.25\n')
  await page.locator('.tr').first().locator('.rowactions').click()
  await page.getByRole('button', { name: 'Copiar como JSON' }).click()
  await expect.poll(async () => (await copied()).length).toBe(1)
  expect(JSON.parse((await copied())[0])).toEqual([{ a: '500,00', b: '1,5', c: '5.', d: '5,', e: 3.25 }])
})

test('copiar como SQL INSERT distingue decimales con cero entero de posibles millares', async ({ page }) => {
  const copied = await mockClipboard(page)
  await openTable(page, 'a;b;c;d\n0,125;-0,125;0,12;1,234\n')
  await page.locator('.tr').first().locator('.rowactions').click()
  await page.getByRole('button', { name: 'Copiar como SQL INSERT' }).click()
  await expect.poll(async () => (await copied()).length).toBe(1)
  expect((await copied())[0]).toContain("VALUES (0.125, -0.125, 0.12, '1,234')")
})

test('la fila Total de los datos filtra por su valor original', async ({ page }) => {
  await openTable(page, 'Grupo;Valor\nTotal;5\nA;10\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Tablas dinámicas y gráficos…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('button', { name: 'Calcular tabla' }).click()
  await dialog.getByRole('button', { name: 'Total (dato)', exact: true }).click()
  await expect(page.locator('.resultcount')).toContainText('1 de 2')
  await expect(page.locator('.tr .td').first()).toHaveText('Total')
})

test('el gráfico circular avisa cuando todos los valores son negativos', async ({ page }) => {
  await openTable(page, 'Grupo;Valor\nA;-10\nB;-5\n')
  await page.getByRole('button', { name: 'Analizar', exact: true }).click()
  await page.getByRole('button', { name: 'Tablas dinámicas y gráficos…' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('tab', { name: 'Gráficos', exact: true }).click()
  await dialog.locator('select').filter({ has: page.locator('option[value="pie"]') }).selectOption('pie')
  await dialog.getByLabel('Agregación del gráfico').selectOption('sum')
  await dialog.getByRole('button', { name: 'Generar gráfico', exact: true }).click()
  await expect(dialog).toContainText('Los gráficos de sectores no admiten valores negativos.')
})
